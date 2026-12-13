#!/usr/bin/env python3
"""Gate 1 driver for accounts-shell (from helpers-b).
Usage: diff.py CASESET RAILS_URL RUST_URL SEED_CMD DB RAILS_CONTAINER
Read cases run on one seed: Rails twice (self-consistency) and Rust once.
Write cases reseed before each side and compare HTTP + `rows` SQL output."""
import base64, json, os, re, subprocess, sys, time, urllib.error, urllib.parse, urllib.request
_HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, _HERE)
sys.path.insert(0, os.path.dirname(_HERE))
import cases as C
import gate_db
from served import served_by

SEED_DAY = time.strftime('%Y-%m-%d', time.gmtime())
caseset, RAILS, RUST, SEED_CMD, DB, RAILS_C = sys.argv[1:7]
HEADERS = [
    "content-type", "location", "cache-control", "link", "pragma",
    "content-disposition", "www-authenticate", "content-security-policy",
    "access-control-allow-origin", "access-control-allow-credentials",
    "access-control-allow-methods", "access-control-allow-headers",
]

def seed():
    global RAILS, RUST
    # Optional private gate cache for reruns. Never reuse a different
    # script, scenario, day or slot's database.
    cache = os.environ.get("SEED_CACHE")
    if cache:
        import hashlib
        from pathlib import Path
        script = Path(SEED_CMD.split("< '")[-1].rstrip("'"))
        key = hashlib.sha256(script.read_bytes() + (DB + SEED_DAY + SEED_CMD).encode()).hexdigest()
        path = Path(cache) / key
    if cache and path.exists():
        s, snap = json.loads(path.read_text())
        restore_db(snap)
    else:
        out = subprocess.check_output(SEED_CMD, shell=True, text=True)
        s = json.loads([l for l in out.splitlines() if l.startswith("{")][-1])
        if cache:
            path.write_text(json.dumps([s, snapshot_db()]))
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
    if getattr(c, "token", None):
        h["Authorization"] = "Bearer " + s[c.token + "_token"]
    extra = dict(c.headers)
    pre = extra.pop("x-w22-session-from", None)
    h.update(extra)
    if pre:
        # carry the session a logged-out GET leaves (e.g. `session[:return_to]`)
        h0 = {k: v for k, v in h.items() if k != "X-Canvas-Test-Pseudonym"}
        try:
            r0 = opener.open(urllib.request.Request(base + pre, headers=h0), timeout=120)
        except urllib.error.HTTPError as e:
            r0 = e
        h["Cookie"] = "; ".join(v.split(";")[0] for v in (r0.headers.get_all("Set-Cookie") or [])
                                if v.startswith("_normandy_session="))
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
    hdrs = {k.lower(): v for k, v in r.headers.items()}
    obs_cookies = sorted(
        v for v in (r.headers.get_all("Set-Cookie") or [])
        if v.startswith("k5_observed_user_for_")
    )
    if obs_cookies:
        hdrs["x-obs-cookies"] = "; ".join(obs_cookies)
    return r.status, hdrs, r.read().decode("utf-8", "replace")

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
    b = norm_files_contexts(b)
    b = re.sub(r"([?&]quota_exemption=)[a-f0-9]{10}\b", r"\1RANDOM", b)
    b = re.sub(r'sf_verifier=([A-Za-z0-9._~+/-]+)', norm_jwt_match, b)
    b = re.sub(r'(csrf|nonce|request_id|session_id|authenticity_token|page_view_id)(\\?"?\s*[:=]?\s*\\?"?)[A-Za-z0-9._~+/=%-]{5,}', r'\1 U', b)
    b = re.sub(r'content="[A-Za-z0-9+/=%_-]{40,}"', 'content="TOKEN"', b)
    b = re.sub(r'verifier=[A-Za-z0-9._~+/=%-]+', 'verifier=V', b)
    b = re.sub(SEED_DAY + r'[T ][0-9:.]+Z?', 'SEEDTIME', b)
    b = re.sub(r'Unexpected error, ID: \d+', 'Unexpected error, ID: N', b)
    b = re.sub(r'"error_report_id":\s*\d+', '"error_report_id":N', b)
    # `encrypt_password`'s random IV (the DB diff masks the columns too)
    b = re.sub(r'"(turnitin_crypted_secret|turnitin_salt)":"[A-Za-z0-9+/=\\n]+"', r'"\1":"ENC"', b)
    b = re.sub(r'"lti_id":"[0-9a-f-]{36}"', '"lti_id":"UUID"', b)
    # random per run: `lti_context_id` and the `secure_params` JWT carrying it
    b = re.sub(r'[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}', 'UUID', b)
    b = re.sub(r'"secure_params":"[A-Za-z0-9._-]+"', '"secure_params":"JWT"', b)
    # a new course's `uuid` is random per run
    b = re.sub(r'"uuid":"[0-9A-Za-z]{40}"', '"uuid":"UUID"', b)
    b = re.sub(r'""[0-9A-Za-z]{6}""', '""CODE""', b)
    if b.startswith("Last Name,First Name,SIS ID,Pairing Code,Expires At\n"):
        lines = b.splitlines()
        b = "\n".join([lines[0]] + sorted(lines[1:])) + "\n"
    b = re.sub(r'while\(1\);', '', b)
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
    for h in HEADERS + ["x-obs-cookies"]:
        if h == "content-security-policy" and not (a[1].get("content-type") or "").startswith("text/html"):
            continue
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
    server = served_by(b[1]) if RAILS != RUST else "rails"
    if RAILS != RUST and server != "rust":
        probs.append(f"served by {server}")
    who_served = f" ({server})"
    print(("SAME " if not probs else "DIFF ") + name + f" [{a[0]} {a[1].get('location', '')}]{who_served}{json_order_note}" + selfdiff, flush=True)
    for p in probs:
        print("   " + p, flush=True)
    return not probs

def dump_tables(raw=None):
    """Every table's rows after a write (pg_dump COPY blocks), by table."""
    return gate_db.tables(raw if raw is not None else snapshot_db())

# columns whose values are random per run (masked in the full DB diff)
# rule 3: values random per run (tokens, salts, codes); rule 5: Ruby process facts
MASK = {"request_context_id", "backtrace", "uuid", "pid", "hostname", "request_id", "lti_context_id",
        "crypted_password", "password_salt", "persistence_token", "single_access_token", "perishable_token",
        "confirmation_code", "code", "lti_id", "anonymous_id",
        # `"#{uuid}:canvas-lms"`, from the random uuid
        "lti_guid",
        # `encrypt_password` uses a random IV (decrypted and compared separately)
        "turnitin_crypted_secret", "turnitin_salt",
        # the remember-me token is random (`SessionPersistenceToken.generate`)
        "token_salt", "crypted_token"}

# (table, column) Rails writes from the wall clock, not the frozen test clock
# (`UserAccountAssociation` upserts use the database's now()), so two Rails
# runs differ.
MASK_TABLE = {("user_account_associations", "updated_at"),
              # `update_or_create_participant` stamps both servers' wall clocks
              ("discussion_entry_participants", "created_at"), ("discussion_entry_participants", "updated_at"),
              # `SubmissionLifecycleManager` inserts with the database's now()
              ("submissions", "created_at"), ("submissions", "updated_at")}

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
        row = re.sub(r'[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}', 'UUID', "\t".join(f))
        # ActiveRecord embeds process-local Ruby class object ids in
        # AssociationTypeMismatch. Keep both class names and the value.
        if table == "error_reports" and "which is an instance of" in row:
            row = re.sub(r'\(#\d+\)', '', row)
            # The ids move Psych's wrap column within this scalar.
            row = re.sub(r'exception_message: .*?(?=\\nhostname:)', lambda m: m[0].replace(r'\n  ', ' '), row)
        # a new channel's random `confirmation_code` in its registration link
        out.append(re.sub(r'/register/[A-Za-z0-9]{25}\b', '/register/CODE', row))
    return sorted(out)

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
            d = [f"{n}={show(x[i], y[i])}" for i, n in enumerate(names) if i < len(x) and i < len(y) and x[i] != y[i]]
            probs.append(f"table {t} row {k}: " + "; ".join(d))
    return probs

ok = total = 0
s = seed()
initial_cases = C.SETS[caseset](s)
if os.environ.get("ONLY"):
    initial_cases = [c for c in initial_cases if re.search(os.environ["ONLY"], c.name)]
snap = snapshot_db()
# FORCE_SQL: schema SQL run after the seed and snapshot (restores are
# data-only, so a trigger here stays for every case), to force an error.
if os.environ.get("FORCE_SQL"):
    subprocess.run(["docker", "exec", "-i", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", DB, "-q",
                    "-v", "ON_ERROR_STOP=1", "-c", os.environ["FORCE_SQL"]], check=True)

# Even page views and rejected requests may persist terms, a locale,
# or an error report. Compare all public rows after every request.
for idx in range(len(initial_cases)):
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
