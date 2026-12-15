#!/usr/bin/env python3
"""Gate 1 driver for w25 lti (slot 14).
Usage: diff.py CASESET RAILS_URL RUST_URL SEED_CMD DB RAILS_CONTAINER"""
import base64, json, os, re, subprocess, sys, time, urllib.error, urllib.parse, urllib.request
_HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, _HERE)
sys.path.insert(0, os.path.dirname(_HERE))
import cases as C
import pns
try:
    from served import served_by
except Exception:
    served_by = None

SEED_DAY = time.strftime('%Y-%m-%d', time.gmtime())
caseset, RAILS, RUST, SEED_CMD, DB, RAILS_C = sys.argv[1:7]
HEADERS = [
    "content-type", "location", "cache-control", "link", "pragma",
    "content-disposition", "www-authenticate", "set-cookie",
    "access-control-allow-origin", "access-control-allow-credentials",
    "access-control-allow-methods", "access-control-allow-headers",
]

def seed():
    global RAILS, RUST
    out = subprocess.check_output(SEED_CMD, shell=True, text=True)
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
    return str(int(m.group(1)) + 1) if m else "13"

import gate_db
UUID_RE = re.compile(r"\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b")

def snapshot_db():
    return gate_db.snapshot(DB)

def restore_db(snap):
    gate_db.restore(DB, snap, _redis_db())

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None
opener = urllib.request.build_opener(NoRedirect)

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
    try:
        r = opener.open(urllib.request.Request(base + c.path, data=data, headers=h, method=c.method), timeout=120)
    except urllib.error.HTTPError as e:
        r = e
    hd = {k.lower(): v for k, v in r.headers.items()}
    # which cookies were set, with their attributes but not their values
    # Rails writes a session for a test pseudonym or a token on any route;
    # only a microfrontends redirect writes it itself
    cookies = [re.sub(r"=[^;]*", "=V", k, count=1) for k in (r.headers.get_all("Set-Cookie") or [])]
    if not (c.name.startswith("mf ") and r.status == 302):
        cookies = [k for k in cookies if not k.startswith("_normandy_session=")]
    hd["set-cookie"] = " | ".join(sorted(cookies))
    return r.status, hd, r.read().decode("utf-8", "replace")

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
    b = norm_files_contexts(b)
    # Course#set_self_enrollment_code samples six characters for a new code.
    if caseset == "k523":
        b = re.sub(r'/enroll/[ABCDEFGHJKLMNPRTWXY346789]{6}(?=")', '/enroll/CODE', b)
    b = re.sub(r'sf_verifier=([A-Za-z0-9._~+/-]+)', norm_jwt_match, b)
    b = re.sub(r'(csrf|nonce|request_id|session_id|authenticity_token|page_view_id|ASSIGNMENT_SECURE_PARAMS)(\\?"?\s*[:=]?\s*\\?"?)[A-Za-z0-9._~+/=%-]{5,}', r'\1 U', b)
    b = re.sub(r'content="[A-Za-z0-9+/=%_-]{40,}"', 'content="TOKEN"', b)
    b = re.sub(SEED_DAY + r'[T ][0-9:.]+Z?', 'SEEDTIME', b)
    b = re.sub(r'Unexpected error, ID: \d+', 'Unexpected error, ID: N', b)
    # SupportHelpers::Fixer#job_id: Time.now.to_i + Random.rand(1000)
    b = re.sub(r'(Enqueued \w+) #\d+', r'\1 #N', b)
    b = re.sub(r'"error_report_id":\s*\d+', '"error_report_id":N', b)
    b = re.sub(r'"lti_id":"[0-9a-f-]{36}"', '"lti_id":"UUID"', b)
    b = re.sub(r'"secure_params":"[^"]+"', '"secure_params":"JWT"', b)
    # a refreshed services JWT is encrypted with a random IV; its claims
    # are checked from DUMP files with decode_jwts.rb
    b = re.sub(r'"token":"[A-Za-z0-9+/=_.-]{40,}"', '"token":"JWT"', b)
    b = re.sub(r'"lti_context_id":"[0-9a-f-]{36}"', '"lti_context_id":"UUID"', b)
    # UserContent.escape random per-iframe UUID (SecureRandom.uuid)
    b = re.sub(r'(name|target)="[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}"', r'\1="UUID"', b)
    b = re.sub(r'id="form-[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}"', 'id="form-UUID"', b)
    b = re.sub(r'"uuid":"[0-9A-Za-z]{40}"', '"uuid":"UUID"', b)
    b = re.sub(r'"validation_token":"[0-9a-f]{64}"', '"validation_token":"V"', b)
    b = UUID_RE.sub("UUID", b)
    b = re.sub(r'while\(1\);', '', b)
    b = re.sub(r'>\s+<', '><', b)
    # comments, padding inside a class list, and whitespace at a text
    # node's edges render the same (the modules fragments drop the comments)
    b = re.sub(r'<!--.*?-->', '', b, flags=re.S)
    b = re.sub(r'class="\s*([^"]*?)\s*"', r'class="\1"', b)
    b = re.sub(r'>\s+', '>', b)
    b = re.sub(r'\s+<', '<', b)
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
    raw = raw if raw is not None else snapshot_db()
    out = {}
    for m in re.finditer(r'COPY public\.(\S+) \(([^)]+)\) FROM stdin;\n(.*?)\\\.\n', raw, re.S):
        out[m.group(1)] = (m.group(2), sorted(m.group(3).splitlines()))
    return out

MASK = {"validation_token", "temporary_user_code", "request_context_id", "backtrace", "uuid", "pid", "hostname", "request_id", "lti_context_id",
        "crypted_password", "password_salt", "persistence_token", "single_access_token", "perishable_token",
        "confirmation_code", "code", "lti_id", "anonymous_id"}

MASK_TABLE = {("user_account_associations", "updated_at"),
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
        f = [UUID_RE.sub("UUID", re.sub(SEED_DAY + r'[T ][0-9:.]+( Z)?', 'NOW', x)) for x in f]
        # the WAL position a job waits on, and YAML quoting a random uuid may need
        f = [re.sub(r"'UUID'", "UUID", re.sub(r':xlog_location: [0-9A-F/]+', ':xlog_location: X', x)) for x in f]
        if "data" in names:
            i = names.index("data")
            if i < len(f):
                f[i] = re.sub(r'(hostname|pid|request_id|session_id|REMOTE_ADDR|hash|lti_id): [^\\]*', r'\1: M', f[i])
        # PostgreSQL prints the SQL source and caret for Rails literals only.
        # Keep the exception class, cause and offending timestamp on both sides.
        if table == "error_reports" and "timestamp out of range" in l:
            f = [re.sub(r"\\n *LINE 1: [^\\]*\\n *\^", "", x) for x in f]
        out.append("\t".join(f))
    return sorted(out)

def same_yaml(left, right):
    """Compare tagged data, expanding the shared timezone anchors from Psych."""
    import yaml
    def expand(node):
        if isinstance(node, yaml.MappingNode):
            return node.tag, {expand(k): expand(v) for k, v in node.value}
        if isinstance(node, yaml.SequenceNode):
            return node.tag, [expand(v) for v in node.value]
        return node.tag, node.value
    def load(value):
        return expand(yaml.compose(value.replace(r"\n", "\n"), Loader=yaml.SafeLoader))
    try:
        return load(left) == load(right)
    except (yaml.YAMLError, TypeError, AttributeError):
        return False


def full_diff(ta, tb, original_submissions):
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
            # SubmissionLifecycleManager inserts with PostgreSQL now()
            # outside Timecop. Only normalize a fresh, unsubmitted row
            # with equal creation and update times on both sides.
            if t == "submissions" and k not in original_submissions:
                start, end = names.index("created_at"), names.index("updated_at")
                state = names.index("workflow_state")
                if (x[state] == y[state] == "unsubmitted"
                        and x[start] == x[end] == "NOW"
                        and y[start] == y[end] == "2026-05-04 12:00:00"):
                    y[start] = y[end] = "NOW"
                    if x == y:
                        continue
            def show(a, b):
                k = next((j for j in range(min(len(a), len(b))) if a[j] != b[j]), min(len(a), len(b)))
                k = max(0, k - 30)
                return f"{a[k:k + 120]!r}/{b[k:k + 120]!r}" if k else f"{a[:80]!r}/{b[:80]!r}"
            d = [f"{n}={show(x[i], y[i])}" for i, n in enumerate(names) if i < len(x) and i < len(y) and x[i] != y[i]]
            if caseset == "linked" and t in ("submissions", "versions_0"):
                d = [diff for diff in d if not any(diff.startswith(n + "=") and same_yaml(x[i], y[i])
                     for i, n in enumerate(names) if n in ("yaml", "turnitin_data"))]
            if d:
                probs.append(f"table {t} row {k}: " + "; ".join(d))
    return probs

ok = total = 0
s = seed()
initial_cases = C.SETS[caseset](s)
if os.environ.get("ONLY"):
    initial_cases = [c for c in initial_cases if re.search(os.environ["ONLY"], c.name)]
read_idxs = [i for i, c in enumerate(initial_cases) if not c.write]
write_idxs = [i for i, c in enumerate(initial_cases) if c.write]
snap = snapshot_db() if write_idxs else None
original_submissions = {line.split("\t", 1)[0] for line in dump_tables(snap).get("submissions", ("", []))[1]} if snap else set()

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

def first_of(sql, among):
    """The first id of Rails' tool statement that is one of AMONG."""
    ids = [int(x) for x in rows(sql).split() if x.strip().isdigit()]
    return next((i for i in ids if i in among), None)

def picked(sql):
    out = rows(sql).strip()
    return int(out) if out.isdigit() else None

for idx in write_idxs:
    total += 1
    c = initial_cases[idx]
    sql = c.rows(s) if callable(c.rows) else c.rows
    pick = c.pick(s) if getattr(c, "pick", None) else None
    restore_db(snap)
    ea = first_of(*pick[:2]) if pick else None
    if caseset == "signed":
        pos = len(pns.messages())
    ra = send(RAILS, s, c); da = rows(sql); fa = dump_tables()
    if caseset == "signed":
        expected = pns.notices(pos, s["jwk"])
        pos = len(pns.messages())
    pa = picked(pick[2]) if pick else None
    restore_db(snap)
    eb = first_of(*pick[:2]) if pick else None
    rb = send(RUST, s, c); db = rows(sql); fb = dump_tables()
    pb = picked(pick[2]) if pick else None
    if os.environ.get("DUMP"):
        open(f"{os.environ['DUMP']}.{idx}.rails", "w").write(ra[2]); open(f"{os.environ['DUMP']}.{idx}.rust", "w").write(rb[2])
    same = compare(c.name, ra, rb)
    probs = full_diff(fa, fb, original_submissions)
    if caseset == "signed":
        actual = pns.notices(pos, s["jwk"])
        print(f"   SQS batches: {len(expected)}/{len(actual)}")
        if actual != expected:
            probs.append(f"SQS differs: {expected} vs {actual}")
    if pick:
        # Rails leaves ORDER BY ties to PostgreSQL, whose order changes
        # with each restore: each side must pick the first tool of Rails'
        # own statement in its state; the pick's rows then differ only by it.
        print(f"   pick: rails {pa} (statement first {ea}), rust {pb} (statement first {eb})", flush=True)
        if pa != ea or pb != eb or pa is None:
            same = False
        elif pa != pb:
            probs = [p for p in probs if not any(p.startswith(f"table {t} ") for t in pick[3])]
    for p in probs:
        print("   " + p[:1500], flush=True)
        same = False
    if da != db:
        i = next((i for i in range(min(len(da), len(db))) if da[i] != db[i]), min(len(da), len(db)))
        print(f"   rows differ\n   R: {da[max(0, i - 200):i + 400]}\n   S: {db[max(0, i - 200):i + 400]}")
        same = False
    ok += same
print(f"{ok} of {total} identical")
sys.exit(0 if ok == total else 1)
