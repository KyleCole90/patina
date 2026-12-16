#!/usr/bin/env python3
"""Gate 1 driver for helpers-b (from helpers-misc).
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
    "content-disposition", "www-authenticate",
    "access-control-allow-origin", "access-control-allow-credentials",
    "access-control-allow-methods", "access-control-allow-headers", "set-cookie",
]

def seed():
    global RAILS, RUST
    out = subprocess.check_output(SEED_CMD, shell=True, text=True)
    s = json.loads([l for l in out.splitlines() if l.startswith("{")][-1])
    same = RAILS == RUST
    subprocess.run(["docker", "restart", RAILS_C], stdout=subprocess.DEVNULL, check=True)
    ip = subprocess.check_output(
        ["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{println .IPAddress}}{{end}}", RAILS_C],
        text=True,
    ).strip()
    ip = next(a for a in ip.split() if not a.startswith(("198.18.", "198.19.")))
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

def redis(*cmd):
    return subprocess.run(["docker", "exec", gate_db.REDIS, "redis-cli", "-n", _redis_db(), *cmd],
                          capture_output=True, text=True, check=True).stdout

def redis_setup(s, c):
    """A case's `redis` commands run after the restore (debugging, cutoffs)."""
    for cmd in (c.redis(s) if callable(c.redis) else c.redis or []):
        redis(*cmd)

# keys this area writes; values mask random tokens (nonces, states, JWTs)
REDIS_KEYS = ["auth_provider_refresh_*", "auth_provider_debugging*", "oidc_*", "service:timeouts:*"]

def redis_dump():
    out = {}
    for pat in REDIS_KEYS:
        for k in redis("--scan", "--pattern", pat).split():
            v = redis("GET", k).strip()
            out[re.sub(r'[0-9a-f]{32,}', 'H', k)] = re.sub(r'[A-Za-z0-9_\-.%]{20,}', 'T', v)
    return out

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None
opener = urllib.request.build_opener(NoRedirect)

def one(base, s, c, jar, prev=None):
    for k in getattr(c, "drop", []):
        jar.pop(k, None)
    h = {
        "Host": "www.example.com",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": "2026-12-10T12:00:00.000000Z",
        "X-Canvas-Test-Time-Frozen": "1",
        "X-Canvas-Test-Domain-Root-Account": str(s[c.root]),
        "Accept": c.accept,
    }
    if c.who:
        h["X-Canvas-Test-Pseudonym"] = str(s[c.who + "_p"])
    if getattr(c, "token", None):
        h["Authorization"] = "Bearer " + s[c.token + "_token"]
    if jar:
        h["Cookie"] = "; ".join(f"{k}={v}" for k, v in jar.items())
    h.update(c.headers)
    # "@jar": the masked token the `_csrf_token` cookie holds
    if h.get("X-CSRF-Token") == "@jar":
        h["X-CSRF-Token"] = urllib.parse.unquote(jar.get("_csrf_token", ""))
    data = None
    if c.raw_body is not None:
        data = c.raw_body
    elif c.json_body is not None:
        data = json.dumps(c.json_body).encode()
        h["Content-Type"] = "application/json"
    elif c.form is not None:
        # a callable form reads the previous step's body (a secret on a page)
        form = c.form(s, prev or "") if callable(c.form) else c.form
        data = urllib.parse.urlencode(form, doseq=True).encode()
        h["Content-Type"] = "application/x-www-form-urlencoded"
    # a two-argument path reads the previous step's body (a redirect's URL)
    if callable(c.path):
        path = c.path(s, prev or "") if c.path.__code__.co_argcount == 2 else c.path(s)
    else:
        path = c.path
    try:
        r = opener.open(urllib.request.Request(base + path, data=data, headers=h, method=c.method), timeout=120)
    except urllib.error.HTTPError as e:
        r = e
    cookies = r.headers.get_all("Set-Cookie") or []
    for ck in cookies:
        k, _, v = ck.split(";")[0].partition("=")
        if v == "" or "max-age=0" in ck.lower():
            jar.pop(k, None)
        else:
            jar[k] = v
    hd = {k.lower(): v for k, v in r.headers.items()}
    hd["set-cookie"] = ",".join(sorted({ck.split("=")[0] for ck in cookies}))
    return r.status, hd, r.read().decode("utf-8", "replace")

def send(base, s, c):
    jar = {}
    prev = None
    for step in c.pre:
        _, hd, body = one(base, s, step, jar, prev)
        # the next step may read the body or a redirect's Location
        prev = body + ("\nLocation: " + hd["location"] if "location" in hd else "")
    return one(base, s, c, jar, prev)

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
    if caseset == "credentials" and b.startswith('{"access_token":'):
        import hashlib, hmac, uuid
        body = json.loads(b)
        token = body.pop("access_token")
        h, c, signature = token.split(".")
        decode = lambda x: base64.urlsafe_b64decode(x + "=" * (-len(x) % 4))
        header, claims = json.loads(decode(h)), json.loads(decode(c))
        assert header["alg"] == "HS256"
        assert hmac.compare_digest(decode(signature), hmac.digest(s["test_signing_key"].encode(), (h + "." + c).encode(), hashlib.sha256))
        assert uuid.UUID(claims.pop("jti")).version == 4
        return json.dumps([body, header, claims], sort_keys=True)
    b = norm_files_contexts(b)
    # Rails masks each hidden CSRF field independently on every render.
    b = re.sub(r'(name="authenticity_token" value=")[A-Za-z0-9+/=_-]{80,}(")', r'MASKED', b)
    if caseset == "token_scopes":
        b = re.sub(r'("visible_token":")[A-Za-z0-9._~-]{60,}(")', r'\1TOKEN\2', b)
    b = re.sub(r'sf_verifier=([A-Za-z0-9._~+/-]+)', norm_jwt_match, b)
    b = re.sub(r'(csrf|nonce|request_id|session_id|authenticity_token|page_view_id)(\\?"?\s*[:=]?\s*\\?"?)[A-Za-z0-9._~+/=%-]{5,}', r'\1 U', b)
    b = re.sub(r'content="[A-Za-z0-9+/=%_-]{40,}"', 'content="TOKEN"', b)
    b = re.sub(r'verifier=[A-Za-z0-9._~+/=%-]+', 'verifier=V', b)
    # redirect_proxy echoes the same signed state from the seed on both sides.
    if caseset != "security":
        b = re.sub(r'state=[A-Za-z0-9._~+/=%-]+', 'state=JWT', b)
    b = re.sub(SEED_DAY + r'[T ][0-9:.]+Z?', 'SEEDTIME', b)
    b = re.sub(r'Unexpected error, ID: \d+', 'Unexpected error, ID: N', b)
    b = re.sub(r'"error_report_id":\s*\d+', '"error_report_id":N', b)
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
    # a new OTP secret is random: its key and QR code
    b = re.sub(r'(otp-login__secret-key">)[A-Z2-7]{32}<', r'\1SECRET<', b)
    b = re.sub(r'data:image/png;base64,[A-Za-z0-9+/=\n]+', 'data:image/png;base64,QR', b)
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
    server = served_by(b[1])
    who_served = f" ({server})"
    if server != "rust" and RUST != RAILS:
        probs.append(f"expected Rust to serve request, got {server}")
    print(("SAME " if not probs else "DIFF ") + name + f" [{a[0]} {a[1].get('location', '')}]{who_served}{json_order_note}" + selfdiff, flush=True)
    for p in probs:
        print("   " + p, flush=True)
    return not probs

def dump_tables(raw=None):
    """Every table's rows after a write (pg_dump COPY blocks), by table."""
    return gate_db.tables(raw if raw is not None else snapshot_db())

# columns whose values are random per run (masked in the full DB diff)
# rule 3: values random per run (tokens, salts, codes); rule 5: Ruby process facts
MASK = {"request_context_id", "lti_guid", "backtrace", "uuid", "pid", "hostname", "request_id", "lti_context_id",
        "crypted_password", "password_salt", "persistence_token", "single_access_token", "perishable_token",
        "confirmation_code", "code", "lti_id", "anonymous_id",
        "otp_secret_key_enc", "otp_secret_key_salt"}

# (table, column) Rails writes from the wall clock, not the frozen test clock
# (`UserAccountAssociation` upserts use the database's now()), so two Rails
# runs differ.
MASK_TABLE = {("user_account_associations", "updated_at"),
              # `update_or_create_participant` stamps both servers' wall clocks
              ("discussion_entry_participants", "created_at"), ("discussion_entry_participants", "updated_at"),
              # `SubmissionLifecycleManager` inserts with the database's now()
              ("submissions", "created_at"), ("submissions", "updated_at")}

if caseset == "token_scopes":
    MASK_TABLE.update(("access_tokens", c) for c in ("crypted_token", "crypted_refresh_token", "token_hint"))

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
        out.append(re.sub(r'[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}', 'UUID', "\t".join(f)))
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
        open(f"{os.environ['DUMP']}.{idx}.rails", "w").write(json.dumps(ra[1], indent=1) + "\n" + ra[2]); open(f"{os.environ['DUMP']}.{idx}.rust", "w").write(json.dumps(rb[1], indent=1) + "\n" + rb[2])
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
    restore_db(snap); redis_setup(s, c)
    ra = send(RAILS, s, c); da = rows(sql); fa = dump_tables(); ka = redis_dump()
    if os.environ.get("RAILS_CHANGES"):
        print(f"== Rails changes for {c.name}:", flush=True)
        for p in full_diff(dump_tables(snap), fa):
            print("   " + p.replace("rails", "before").replace("rust", "after")[:3000], flush=True)
    restore_db(snap); redis_setup(s, c)
    rb = send(RUST, s, c); db = rows(sql); fb = dump_tables(); kb = redis_dump()
    if os.environ.get("DUMP"):
        open(f"{os.environ['DUMP']}.{idx}.rails", "w").write(json.dumps(ra[1], indent=1) + "\n" + ra[2]); open(f"{os.environ['DUMP']}.{idx}.rust", "w").write(json.dumps(rb[1], indent=1) + "\n" + rb[2])
    same = compare(c.name, ra, rb)
    for p in full_diff(fa, fb):
        print("   " + p[:1500], flush=True)
        same = False
    if ka != kb:
        for k in sorted(set(ka) | set(kb)):
            if ka.get(k) != kb.get(k):
                print(f"   redis {k}: {ka.get(k)!r:.300} vs {kb.get(k)!r:.300}", flush=True)
        same = False
    if da != db:
        i = next((i for i in range(min(len(da), len(db))) if da[i] != db[i]), min(len(da), len(db)))
        print(f"   rows differ\n   R: {da[max(0, i - 200):i + 400]}\n   S: {db[max(0, i - 200):i + 400]}")
        same = False
    ok += same
print(f"{ok} of {total} identical")
sys.exit(0 if ok == total else 1)
