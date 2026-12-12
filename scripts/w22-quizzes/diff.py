#!/usr/bin/env python3
"""Gate 1 driver for w22-quizzes (from helpers-b).
Usage: diff.py CASESET RAILS_URL RUST_URL SEED_CMD DB RAILS_CONTAINER
Read cases run on one seed: Rails twice (self-consistency) and Rust once.
Write cases reseed before each side and compare HTTP + `rows` SQL output."""
import base64, json, os, re, subprocess, sys, time, urllib.error, urllib.parse, urllib.request
_HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, _HERE)
sys.path.insert(0, os.path.dirname(_HERE))
import cases as C
import gate_db
# Docker's log stream can trail a completed response on busy slots.
os.environ.setdefault("SERVED_MISS_WAIT", "3")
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
    seeded = subprocess.run(SEED_CMD, shell=True, text=True, capture_output=True)
    if seeded.returncode:
        sys.stderr.write(seeded.stderr)
        seeded.check_returncode()
    out = seeded.stdout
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

def send(base, s, c):
    from http.cookies import SimpleCookie
    cookies = SimpleCookie()
    for step in c.before:
        status, headers, _ = send_one(base, s, step, cookies)
        source = served_by(headers) if base == RUST and RUST != RAILS else "rails"
        if status >= 400 or (base == RUST and RUST != RAILS and source != "rust"):
            raise ValueError(f"{c.name} setup {step.name} {status} {source}")
    return send_one(base, s, c, cookies)


def send_one(base, s, c, cookies):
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
    if cookies:
        h["Cookie"] = "; ".join(f"{k}={v.coded_value}" for k, v in cookies.items())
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
    for cookie in r.headers.get_all("Set-Cookie", []):
        cookies.load(cookie)
    return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read().decode("utf-8", "replace")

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
    b = re.sub(r'sf_verifier=([A-Za-z0-9._~+/-]+)', norm_jwt_match, b)
    b = re.sub(r'(csrf|nonce|request_id|session_id|authenticity_token|page_view_id)(\\?"?\s*[:=]?\s*\\?"?)[A-Za-z0-9._~+/=%-]{5,}', r'\1 U', b)
    b = re.sub(r'content="[A-Za-z0-9+/=%_-]{40,}"', 'content="TOKEN"', b)
    b = re.sub(r'verifier=[A-Za-z0-9._~+/=%-]+', 'verifier=V', b)
    b = re.sub(r'(name="validation_token" value=")[0-9a-f]{64}"', r'\1U"', b)
    b = re.sub(r'(validation_token|temporary_user_code)(\\?"?\s*[:=]\s*\\?"?)[A-Za-z0-9_]{20,}', r'\1 U', b)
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
    # whitespace at tag edges renders the same (as enrollments/http_diff.py squashes it)
    return re.sub(r'\s+<', '<', re.sub(r'>\s+', '>', re.sub(r'\s+', ' ', b))).strip()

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
    source = served_by(b[1]) if served_by else None
    who_served = f" ({source})" if source else ""
    print(("SAME " if not probs else "DIFF ") + name + f" [{a[0]} {a[1].get('location', '')}]{who_served}{json_order_note}" + selfdiff, flush=True)
    for p in probs:
        print("   " + p, flush=True)
    return not probs and (not os.environ.get("REQUIRE_RUST") or source == "rust")

def dump_tables(raw=None):
    """Every table's rows after a write (pg_dump COPY blocks), by table."""
    return gate_db.tables(raw if raw is not None else snapshot_db())

# columns whose values are random per run (masked in the full DB diff)
# rule 3: values random per run (tokens, salts, codes); rule 5: Ruby process facts
MASK = {"request_context_id", "backtrace", "uuid", "pid", "hostname", "request_id", "lti_context_id",
        "crypted_password", "password_salt", "persistence_token", "single_access_token", "perishable_token",
        "confirmation_code", "code", "lti_id", "anonymous_id", "validation_token", "temporary_user_code"}

# (table, column) Rails writes from the wall clock, not the frozen test clock
# (`UserAccountAssociation` upserts use the database's now()), so two Rails
# runs differ.
MASK_TABLE = {("user_account_associations", "updated_at"),
              # `update_or_create_participant` stamps both servers' wall clocks
              ("discussion_entry_participants", "created_at"), ("discussion_entry_participants", "updated_at"),
              # `SubmissionLifecycleManager` inserts with the database's now()
              ("submissions", "created_at"), ("submissions", "updated_at"),
              ("context_module_progressions", "created_at"),
              # `insert_all` stamps the database's now()
              ("attachment_associations", "created_at"), ("attachment_associations", "updated_at")}

def submission_copies(raw):
    # When a completed practice quiz acquires an assignment, SLM inserts
    # the Submission with database timestamps and a random anonymous_id.
    # Both are copied verbatim into the stream and version YAML.
    raw = re.sub(r"(\\nanonymous_id: )['\"]?[a-zA-Z0-9]{5}['\"]?(?=\\n)", r"\1M", raw)
    def wall_time(match):
        return re.sub(re.escape(SEED_DAY) + r" \d\d:\d\d:\d\d\.\d{9} Z", "WALL_TIME", match[0])
    return re.sub(r"\\n(?:created_at|updated_at): !ruby/object:ActiveSupport::TimeWithZone"
                  r"\\n  utc: .*?\\n  zone: .*?\\n  time: .*?(?=\\n)", wall_time, raw)


def masked(cols, lines, table=""):
    names = [c.strip().strip('"') for c in cols.split(",")]
    idx = [i for i, n in enumerate(names) if n in MASK or (table, n) in MASK_TABLE]
    out = []
    for l in lines:
        f = l.split("\t")
        for i in idx:
            if i < len(f):
                f[i] = "M"
        if table.startswith("versions_"):
            i = names.index("yaml")
            f[i] = re.sub(r"((?:lti_context_id|lti_id): )'([0-9a-f-]{36})'", r"\1\2", f[i])
            if caseset == "participants":
                f[i] = re.sub(r"(validation_token: |temporary_user_code: tmp_)'?[0-9a-f]{64}'?", r"\1M", f[i])
        if caseset == "links" and (table.startswith("versions_") or table == "assessment_questions"):
            i = names.index("question_data" if table == "assessment_questions" else "yaml")
            f[i] = re.sub(r"(\?verifier=)[a-zA-Z0-9]{40}\b", r"\1V", f[i])
        if caseset == "transitions" and table.startswith("versions_") and "Submission" in f[:4]:
            i = names.index("yaml")
            f[i] = submission_copies(f[i])
        if caseset == "transitions" and table == "stream_items" and "Submission" in f:
            i = names.index("data")
            f[i] = submission_copies(f[i])
        if table == "attachments" and caseset == "reports" and "filename" in names:
            i = names.index("filename")
            f[i] = re.sub(r"^(\d+)_\d{1,3}__(report-shared\.csv)$", r"\1_M__\2", f[i])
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
            if os.environ.get("DUMP_ROWS") and os.environ.get("DUMP"):
                with open(f"{os.environ['DUMP']}.{idx}.rows", "a") as f:
                    print(json.dumps([t, k, dict(zip(names, x or [])), dict(zip(names, y or []))]), file=f)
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

def report_files(container, report, restore=False):
    # The SQL snapshot cannot restore the backing CSV after an abort.
    paths = [report["path"], *report["copies"]]
    assert len(set(paths)) == len(paths)
    assert all(re.search(r"/tmp/files/test[0-9]+/[0-9/]+report-(plain|shared|broken)\.csv$", path) for path in paths)
    if restore:
        subprocess.run(["docker", "exec", "-i", container, "sh", "-c",
                        'cat > "$1" && shift && for path do rm -f -- "$path" "${path%/*}/"*_*__"${path##*/}"; done',
                        "restore", *paths], input=report["body"].encode(), check=True)
        return
    digest = subprocess.check_output([
        "docker", "exec", container, "sh", "-c",
        'for path do for file in "$path" "${path%/*}/"*_*__"${path##*/}"; do '
        'if test -f "$file"; then sha256sum "$file"; fi; done; done', "files", *paths,
    ])
    return re.sub(rb"/(\d+)_\d{1,3}__(report-shared\.csv)", rb"/\1_M__\2", digest)


ok = total = 0
service = None
if caseset == "llm":
    from llm_fixture import Fixture
    service = Fixture(RAILS_C)
    SEED_CMD = SEED_CMD.replace("docker exec -i ", f"docker exec -i -e TEST_SERVICE={service.url} ")
elif caseset == "search":
    from llm_fixture import Fixture
    service = Fixture(url=os.environ["SEARCH_URL"])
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
    if os.environ.get("DUMP") and caseset == "search":
        print("Search pagination", c.name, ra[1].get("link"), flush=True)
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
    if service:
        service.take_requests()
    if caseset == "reports":
        report = s[c.name.split()[1]]
        report_files(RAILS_C, report, restore=True)
    ra = send(RAILS, s, c); da = rows(sql); fa = dump_tables()
    if caseset == "reports":
        files = report_files(RAILS_C, report)
    if os.environ.get("DUMP") and caseset == "search":
        print("Search pagination", c.name, ra[1].get("link"), flush=True)
    if service:
        rails_requests = service.take_requests()
    if os.environ.get("RAILS_CHANGES"):
        print(f"== Rails changes for {c.name}:", flush=True)
        for p in full_diff(dump_tables(snap), fa):
            print("   " + p.replace("rails", "before").replace("rust", "after")[:3000], flush=True)
    restore_db(snap)
    if caseset == "reports":
        report_files(RAILS_C, report, restore=True)
    rb = send(RUST, s, c); db = rows(sql); fb = dump_tables()
    if os.environ.get("DUMP"):
        open(f"{os.environ['DUMP']}.{idx}.rails", "w").write(ra[2]); open(f"{os.environ['DUMP']}.{idx}.rust", "w").write(rb[2])
    same = compare(c.name, ra, rb)
    if caseset == "reports" and report_files(RAILS_C, report) != files:
        print("   surviving report files differ")
        same = False
    if service:
        rust_requests = service.take_requests()
        print(f"   Rails service calls {[(r[0], r[1]) for r in rails_requests]}")
        if rails_requests != rust_requests:
            print(f"   service calls differ\n   Rails {rails_requests}\n   Rust {rust_requests}")
            same = False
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
