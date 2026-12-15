#!/usr/bin/env python3
"""Gate 1 driver for wave 22 lti-launch (from lti-tools): LTI 1.3 login
forms are compared by the hint's claims and the id_token payload each
server cached in Redis (nonce/iat/exp masked).
Usage: diff.py CASESET RAILS_URL RUST_URL SEED_CMD DB RAILS_CONTAINER
Read cases run on one seed: Rails twice (self-consistency) and Rust once.
Write cases reseed before each side and compare HTTP + `rows` SQL output."""
import base64, hashlib, hmac, json, os, re, subprocess, sys, time, urllib.error, urllib.parse, urllib.request
import yaml
_HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, _HERE)
sys.path.insert(0, os.path.dirname(_HERE))
import gate_db
import cases as C
try:
    from served import served_by
except Exception:
    served_by = None

SEED_DAY = time.strftime('%Y-%m-%d', time.gmtime())
caseset, RAILS, RUST, SEED_CMD, DB, RAILS_C = sys.argv[1:7]
HEADERS = [
    "content-type", "location", "cache-control", "link", "pragma",
    "content-disposition", "www-authenticate",
    "access-control-allow-origin", "access-control-allow-credentials",
    "access-control-allow-methods", "access-control-allow-headers",
]

def seed():
    global RAILS, RUST
    out = subprocess.check_output(SEED_CMD, shell=True, text=True, stderr=subprocess.DEVNULL)
    s = json.loads([l for l in out.splitlines() if l.startswith("{")][-1])
    same = RAILS == RUST
    subprocess.run(["docker", "restart", RAILS_C], stdout=subprocess.DEVNULL, check=True)
    ip = subprocess.check_output(
        ["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", RAILS_C],
        text=True,
    ).strip()
    RAILS = f"http://{ip}:3000"
    if same:
        RUST = RAILS
    for _ in range(100):
        try:
            urllib.request.urlopen(RAILS + "/health_check", timeout=5)
            break
        except Exception:
            time.sleep(1)
    return s

def _redis_db():
    m = re.search(r'(\d+)$', DB)
    return str(int(m.group(1)) + 1) if m else "9"

def snapshot_db():
    return gate_db.snapshot(DB)


def restore_db(snap):
    gate_db.restore(DB, snap, _redis_db())


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None
opener = urllib.request.build_opener(NoRedirect)

def check_launch_signature(body):
    import html
    url = re.search(r'<form action="(https://tool2\.example\.com/[^"]+)"', body)
    if not url:
        return
    fields = [(name, html.unescape(v)) for name, v in re.findall(
        r'<input type="hidden" name="([^"]+)"[^>]*value="([^"]*)"', body[url.end():].split("</form>", 1)[0])]
    signature = dict(fields)["oauth_signature"]
    quote = lambda value: urllib.parse.quote(value, safe="~-._")
    params = "&".join(sorted(f"{quote(k)}={quote(v)}" for k, v in fields if k != "oauth_signature"))
    base = f"POST&{quote(html.unescape(url[1]))}&{quote(params)}"
    mac = hmac.digest(b"proxy_shared_secret_123&", base.encode(), hashlib.sha1)
    assert hmac.compare_digest(mac, base64.b64decode(signature)), url[1]


def send(base, s, c):
    h = {
        "Host": "www.example.com",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": "2026-05-04T12:00:00.000000Z",
        "X-Canvas-Test-Time-Frozen": "1",
        "X-Canvas-Test-Domain-Root-Account": str(s["root"]),
        "Accept": c.accept,
    }
    if c.who:
        h["X-Canvas-Test-Pseudonym"] = str(s[c.who + "_p"])
    h.update(c.headers)
    data = None
    if c.json_body is not None:
        data = json.dumps(c.json_body).encode()
        h["Content-Type"] = "application/json"
    elif c.form is not None:
        data = urllib.parse.urlencode(c.form, doseq=True).encode()
        h["Content-Type"] = "application/x-www-form-urlencoded"
    redis = ["docker", "exec", "canvas-lms-redis-1", "redis-cli", "-n", _redis_db()]
    if hasattr(c, "launch"):
        key, raw = c.launch
        subprocess.check_call(redis + ["SETEX", key, "300", raw], stdout=subprocess.DEVNULL)
    try:
        r = opener.open(urllib.request.Request(base + c.path, data=data, headers=h, method=c.method), timeout=120)
    except urllib.error.HTTPError as e:
        r = e
    body = r.read().decode("utf-8", "replace")
    if caseset == "messages" and r.status == 200:
        check_launch_signature(body)
    if hasattr(c, "launch"):
        assert subprocess.check_output(redis + ["EXISTS", key]).strip() == b"0", c.name
    if "/jwt_token?" in c.path and r.status == 200:
        token = json.loads(body).get("jwt_token")
        if token:
            header, claims, sig = token.split(".")
            secret = b"secret" if "ctool" in c.name else b"s11"
            mac = hmac.digest(secret, f"{header}.{claims}".encode(), hashlib.sha256)
            assert hmac.compare_digest(mac, decode(sig)), c.name
            payload = json.loads(decode(claims))
            if "lti_message_hint" in payload:
                payload["lti_message_hint"] = json.loads(expand_hint(payload["lti_message_hint"]))
            body = json.dumps([json.loads(decode(header)), payload], sort_keys=True)
    return r.status, {k.lower(): v for k, v in r.headers.items()}, expand_hints(body)


def decode(segment):
    return base64.urlsafe_b64decode(segment + "=" * (-len(segment) % 4))


def expand_hint(tok):
    """Read the cached launch immediately, before the next restore flushes Redis."""
    hint = json.loads(decode(tok.split(".")[1]))
    raw = subprocess.run(["docker", "exec", "canvas-lms-redis-1", "redis-cli", "-n", _redis_db(), "GET",
                          f"{hint.get('context_type')}:external_tool:id_token:{hint.get('verifier')}"],
                         capture_output=True, text=True).stdout.strip()
    for k in ("verifier", "exp"):
        hint[k] = "X"
    payload = json.loads(raw) if raw else None
    if payload:
        for k in ("nonce", "iat", "exp"):
            if k in payload.get("post_payload", {}):
                payload["post_payload"][k] = "X"
    out = json.dumps({"hint": hint, "cached": payload}, sort_keys=True)
    # the deep linking return url's `data` JWT carries a random nonce
    out = re.sub(r'data=[A-Za-z0-9._%-]+', 'data=JWT', out)
    return out


def expand_hints(body):
    def one(m):
        out = expand_hint(m.group(2))
        return m.group(1) + out.replace('"', "&quot;") + m.group(3)
    return re.sub(r'(name="lti_message_hint"[^>]*?value=")([^"]+)(")', one, body)

def norm_jwt_match(m):
    tok = m.group(1)
    parts = tok.split(".")
    if len(parts) != 3:
        return "sf_verifier=BAD"
    try:
        pad = "=" * (-len(parts[1]) % 4)
        claims = json.loads(base64.urlsafe_b64decode(parts[1] + pad))
        claims.pop("jti", None)
        if "fallback_url" in claims and isinstance(claims["fallback_url"], str):
            claims["fallback_url"] = re.sub(r'fallback_ts=\d+', 'fallback_ts=TS', claims["fallback_url"])
        return "sf_verifier=" + json.dumps(claims, sort_keys=True)
    except Exception:
        return "sf_verifier=ERR"

def norm_files_contexts(b):
    """Normalize ENV.FILES_CONTEXTS order (Rails get_all_pertinent_contexts has no ORDER BY)."""
    key = '"FILES_CONTEXTS":['
    idx = b.find(key)
    if idx < 0:
        return b
    start = idx + len(key) - 1
    depth = 0
    ins = False
    esc = False
    end = -1
    for i in range(start, len(b)):
        ch = b[i]
        if ins:
            if esc:
                esc = False
            elif ch == '\\':
                esc = True
            elif ch == '"':
                ins = False
        else:
            if ch == '"':
                ins = True
            elif ch == '[':
                depth += 1
            elif ch == ']':
                depth -= 1
                if depth == 0:
                    end = i + 1
                    break
    if end < 0:
        return b
    try:
        arr = json.loads(b[start:end])
        if isinstance(arr, list):
            arr.sort(key=lambda x: x.get("asset_string", "") if isinstance(x, dict) else "")
            return b[:start] + json.dumps(arr, separators=(",", ":")) + b[end:]
    except Exception:
        pass
    return b

def norm(b):
    if b is None:
        return None
    if 'name="reg_key"' in b:
        fields = dict(re.findall(r'name="(reg_key|reg_password|tool_proxy_guid)"[^>]*value="([^"]+)"', b))
        assert fields["reg_key"] == fields["tool_proxy_guid"] != fields["reg_password"]
        for key in ("reg_key", "reg_password"):
            assert re.fullmatch(r"[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}", fields[key])
            b = b.replace(fields[key], key)
    b = norm_files_contexts(b)
    b = re.sub(r'sf_verifier=([A-Za-z0-9._~+/-]+)', norm_jwt_match, b)
    b = re.sub(r'(csrf|nonce|request_id|session_id|authenticity_token|page_view_id)(\\?"?\s*[:=]?\s*\\?"?)[A-Za-z0-9._~+/=%-]{5,}', r'\1 U', b)
    b = re.sub(r'content="[A-Za-z0-9+/=%_-]{40,}"', 'content="TOKEN"', b)
    b = re.sub(r'verifier=[A-Za-z0-9._~+/=%-]+', 'verifier=V', b)
    b = re.sub(SEED_DAY + r'[T ][0-9:.]+Z?', 'SEEDTIME', b)
    b = re.sub(r'Unexpected error, ID: \d+', 'Unexpected error, ID: N', b)
    b = re.sub(r'"error_report_id":\s*\d+', '"error_report_id":N', b)
    b = re.sub(r'"lti_id":"[0-9a-f-]{36}"', '"lti_id":"UUID"', b)
    # random lti_assignment_id inside the signed JWT, and the per-run LTI ids
    b = re.sub(r'"secure_params":"[^"]+"', '"secure_params":"JWT"', b)
    b = re.sub(r'"lti_context_id":"[0-9a-f-]{36}"', '"lti_context_id":"UUID"', b)
    # a new course's `uuid` is random per run
    b = re.sub(r'"uuid":"[0-9A-Za-z]{40}"', '"uuid":"UUID"', b)
    b = re.sub(r'""[0-9A-Za-z]{6}""', '""CODE""', b)
    if b.startswith("Last Name,First Name,SIS ID,Pairing Code,Expires At\n"):
        lines = b.splitlines()
        b = "\n".join([lines[0]] + sorted(lines[1:])) + "\n"
    b = re.sub(r'while\(1\);', '', b)
    # rule 3: `random_lti_tool_form_id` differs between two Rails runs
    b = re.sub(r'"LTI_TOOL_FORM_ID":"\d+"', '"LTI_TOOL_FORM_ID":"N"', b)
    b = re.sub(r'(tool_form_|tool_content_)\d+', r'\1N', b)
    b = re.sub(r'(data-tool-wrapper-id=")[0-9a-f-]{36}', r'\1UUID', b)
    # LTI 1.1 launch params: a random nonce, so the signature differs too
    b = re.sub(r'(id="oauth_(?:nonce|signature)(?:" value="| U"))[^"]*', r'\1X', b)
    # whitespace between tags (ERB indentation vs compact Rust markup)
    b = re.sub(r'>\s+<', '><', b)
    b = re.sub(r'"\s+>', '">', b)
    return re.sub(r'\s+', ' ', b).strip()

def rows(sql):
    if not sql:
        return ""
    return norm(subprocess.check_output(
        ["docker", "exec", "-i", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", DB, "-At"],
        input=sql,
        text=True,
    ))

def compare(name, a, b, a2=None):
    probs = []
    if a[0] != b[0]:
        probs.append(f"status {a[0]} vs {b[0]}")
    for h in HEADERS:
        va, vb = a[1].get(h), b[1].get(h)
        if h == "location":
            va, vb = norm(va), norm(vb)
        if va != vb:
            probs.append(f"{h}: {va!r} vs {vb!r}")
    x, y = norm(a[2]), norm(b[2])
    json_order_note = ""
    if x != y:
        try:
            jx, jy = json.loads(x), json.loads(y)
        except Exception:
            jx = jy = None
        if jx is not None and jx == jy:
            json_order_note = " (json key-order)"
        else:
            i = next((i for i in range(min(len(x), len(y))) if x[i] != y[i]), min(len(x), len(y)))
            probs.append(f"body\n   R: {x[max(0, i - 180):i + 260]}\n   S: {y[max(0, i - 180):i + 260]}")
    selfdiff = ""
    if a2 is not None and (a2[0], norm(a2[2]), norm(a2[1].get("location"))) != (a[0], x, norm(a[1].get("location"))):
        selfdiff = " (rails differs from itself)"
    who_served = f" ({served_by(b[1])})" if served_by else ""
    print(("SAME " if not probs else "DIFF ") + name + f" [{a[0]} {a[1].get('location', '')}]{who_served}{json_order_note}" + selfdiff, flush=True)
    for p in probs:
        print("   " + p, flush=True)
    return not probs

def dump_tables(raw=None):
    """Every table's rows after a write, by table."""
    return gate_db.tables(raw if raw is not None else snapshot_db())


# columns whose values are random per run (masked in the full DB diff)
# rule 3: values random per run (tokens, salts, codes); rule 5: Ruby process facts
MASK = {"request_context_id", "backtrace", "uuid", "pid", "hostname", "request_id", "lti_context_id",
        "crypted_password", "password_salt", "persistence_token", "single_access_token", "perishable_token",
        "confirmation_code", "code", "lti_id", "anonymous_id"}

# (table, column) Rails writes from the wall clock, not the frozen test clock
# (`UserAccountAssociation` upserts use the database's now()), so two Rails
# runs differ.
MASK_TABLE = {("user_account_associations", "updated_at"),
              ("context_module_progressions", "created_at"),
              # `update_or_create_participant` stamps both servers' wall clocks
              ("discussion_entry_participants", "created_at"), ("discussion_entry_participants", "updated_at")}

def masked(cols, lines, table=""):
    names = [c.strip().strip('"') for c in cols.split(",")]
    idx = [i for i, n in enumerate(names) if n in MASK or (table, n) in MASK_TABLE]
    out = []
    for l in lines:
        f = l.split("\t")
        for i in idx:
            if i < len(f):
                f[i] = "M"
        if "data" in names:
            i = names.index("data")
            if i < len(f):
                f[i] = re.sub(r'(hostname|pid|request_id|session_id|REMOTE_ADDR|hash|lti_id): [^\\]*', r'\1: M', f[i])
        out.append("\t".join(f))
    return sorted(out)

class _AnyTag(yaml.SafeLoader):
    pass
_AnyTag.add_multi_constructor("", lambda loader, suffix, node: (
    loader.construct_mapping(node, deep=True) if isinstance(node, yaml.MappingNode)
    else loader.construct_sequence(node, deep=True) if isinstance(node, yaml.SequenceNode)
    else loader.construct_scalar(node)))

def yaml_diff(a, b):
    """A version's yaml compared as data: key order and anchors don't count.
    Returns the keys whose values differ, or "" when equal."""
    def load(v):
        return yaml.load(v.encode().decode("unicode_escape"), Loader=_AnyTag)
    try:
        ya, yb = load(a), load(b)
    except Exception:
        return f"yaml (unparsed)={a[:80]!r}/{b[:80]!r}"
    # a new assignment's random `lti_context_id`
    for y in (ya, yb):
        if isinstance(y, dict) and "lti_context_id" in y:
            y["lti_context_id"] = "UUID"
    if ya == yb:
        return ""
    keys = sorted(set(ya) | set(yb), key=str)
    return "yaml keys " + ", ".join(f"{k}={ya.get(k, '<none>')!r}/{yb.get(k, '<none>')!r}"[:200]
                                    for k in keys if ya.get(k, "<none>") != yb.get(k, "<none>"))

def full_diff(ta, tb):
    probs = []
    for t in sorted(set(ta) | set(tb)):
        ca, la = ta.get(t, ("", []))
        cb, lb = tb.get(t, ("", []))
        cols = ca or cb
        la, lb = masked(cols, la, t), masked(cols, lb, t)
        if la == lb:
            continue
        names = [c.strip().strip('"') for c in cols.split(",")]
        ra = {l.split("\t")[0]: l.split("\t") for l in la}
        rb = {l.split("\t")[0]: l.split("\t") for l in lb}
        for k in sorted(set(ra) | set(rb), key=lambda x: (len(x), x)):
            x, y = ra.get(k), rb.get(k)
            if x == y:
                continue
            if x is None or y is None:
                probs.append(f"table {t} row {k}: only in {'rust' if x is None else 'rails'}: {(x or y)[:12]}")
                continue
            def show(a, b):
                k = next((j for j in range(min(len(a), len(b))) if a[j] != b[j]), min(len(a), len(b)))
                k = max(0, k - 30)
                return f"{a[k:k + 120]!r}/{b[k:k + 120]!r}" if k else f"{a[:80]!r}/{b[:80]!r}"
            d = [f"{n}={show(x[i], y[i])}" if not (n == "yaml" and t.startswith("versions")) else yaml_diff(x[i], y[i])
                 for i, n in enumerate(names) if i < len(x) and i < len(y) and x[i] != y[i]]
            d = [e for e in d if e]
            if d:
                probs.append(f"table {t} row {k}: " + "; ".join(d))
    return probs

def link_ids(result, tables, returned, case):
    """Compare generated UUIDs by row, checking the same lookup UUID was returned."""
    import uuid
    before = dump_tables(snap)["lti_resource_links"][1]
    existing = {line.split("\t", 1)[0] for line in before}
    cols, rows = tables["lti_resource_links"]
    names = [c.strip().strip('"') for c in cols.split(",")]
    body = result[2]
    seen = set()
    for index, line in enumerate(rows):
        fields = line.split("\t")
        if fields[0] in existing:
            continue
        for name in ("lookup_uuid", "resource_link_uuid"):
            col = names.index(name)
            value = fields[col]
            if fields[names.index("context_type")] == "Assignment" and name == "resource_link_uuid":
                acols, assignments = tables["assignments"]
                keys = [k.strip().strip('"') for k in acols.split(",")]
                assignment = next(r.split("\t") for r in assignments if r.split("\t")[0] == fields[names.index("context_id")])
                assert assignment[keys.index("lti_context_id")] == value
            assert uuid.UUID(value).version == 4 and value not in seen
            seen.add(value)
            if name == "lookup_uuid" and returned:
                assert value in body
            fields[col] = f"{name}-{fields[0]}"
            body = body.replace(value, fields[col])
        rows[index] = "\t".join(fields)
    if case.startswith("response line") and "submissions" in tables:
        # SLM inserts these new submissions with database now().
        cols, rows = tables["submissions"]
        original = {r.split("\t", 1)[0] for r in dump_tables(snap).get("submissions", ("", []))[1]}
        keys = [k.strip().strip('"') for k in cols.split(",")]
        for i, line in enumerate(rows):
            values = line.split("\t")
            if values[0] not in original:
                assert values[keys.index("created_at")] == values[keys.index("updated_at")]
                for k in ("created_at", "updated_at"):
                    values[keys.index(k)] = "WALL CLOCK"
                rows[i] = "\t".join(values)
    return result[0], result[1], body


ok = total = 0
s = seed()
initial_cases = C.SETS[caseset](s)
if os.environ.get("ONLY"):
    initial_cases = [c for c in initial_cases if re.search(os.environ["ONLY"], c.name)]
read_idxs = [i for i, c in enumerate(initial_cases) if not c.write]
write_idxs = [i for i, c in enumerate(initial_cases) if c.write]
snap = snapshot_db() if write_idxs else None
# FORCE_SQL: schema SQL run after the seed and snapshot (restores are
# data-only, so a trigger here stays for every case), to force an error.
if os.environ.get("FORCE_SQL"):
    subprocess.run(["docker", "exec", "-i", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", DB, "-q",
                    "-v", "ON_ERROR_STOP=1", "-c", os.environ["FORCE_SQL"]], check=True)

# Run all read cases (and refused write cases) on the initial seed
for idx in read_idxs:
    c = initial_cases[idx]
    total += 1
    sql = c.rows(s) if callable(c.rows) else c.rows
    ra = send(RAILS, s, c)
    da = rows(sql)
    ra2 = send(RAILS, s, c)
    rb = send(RUST, s, c)
    if os.environ.get("DUMP"):
        open(f"{os.environ['DUMP']}.{idx}.rails", "w").write(ra[2]); open(f"{os.environ['DUMP']}.{idx}.rust", "w").write(rb[2])
    db = rows(sql)
    same = compare(c.name, ra, rb, ra2)
    if sql and da != db:
        print(f"   rows differ\n   R: {da[:600]}\n   S: {db[:600]}", flush=True)
        same = False
    ok += same

# Run write cases, restoring the seeded DB snapshot before each side (fast & identical IDs/UUIDs).
for idx in write_idxs:
    total += 1
    c = initial_cases[idx]
    sql = c.rows(s) if callable(c.rows) else c.rows
    restore_db(snap)
    ra = send(RAILS, s, c); da = rows(sql); fa = dump_tables()
    if os.environ.get("RAILS_CHANGES"):
        print(f"== Rails changes for {c.name}:", flush=True)
        for p in full_diff(dump_tables(snap), fa):
            print("   " + p.replace("rails", "before").replace("rust", "after")[:3000], flush=True)
    restore_db(snap)
    rb = send(RUST, s, c); db = rows(sql); fb = dump_tables()
    if c.name in ("response custom", "response assignment", "tag upgrade", "tag upgrade item") or c.name.startswith(("response module", "response line")):
        returned = c.name in ("response custom", "response assignment")
        ra, rb = link_ids(ra, fa, returned, c.name), link_ids(rb, fb, returned, c.name)
    if os.environ.get("DUMP"):
        open(f"{os.environ['DUMP']}.{idx}.rails", "w").write(ra[2]); open(f"{os.environ['DUMP']}.{idx}.rust", "w").write(rb[2])
    same = compare(c.name, ra, rb)
    for p in full_diff(fa, fb):
        print("   " + p[:1500], flush=True)
        same = False
    if da != db:
        i = next((i for i in range(min(len(da), len(db))) if da[i] != db[i]), min(len(da), len(db)))
        print(f"   rows differ\n   R: {da[max(0, i - 200):i + 400]}\n   S: {db[max(0, i - 200):i + 400]}")
        same = False
    ok += same
print(f"{ok} of {total} identical")
sys.exit(0 if ok == total else 1)
