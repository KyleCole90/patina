#!/usr/bin/env python3
"""Gate 1 driver. Usage: diff.py CASESET RAILS_URL RUST_URL SEED_CMD DB RAILS_CONTAINER
Each case set in cases.py is a function (seed) -> list of Case. Read cases run
on one seed: Rails twice (to find fields that differ between Rails runs) and
Rust once. A write case snapshots the seeded DB once, restores it before each
side (Rails and Rust), and compares the rows its `rows` SQL selects."""
import json, os, re, subprocess, sys, tempfile, time, urllib.error, urllib.parse, urllib.request
# CASES_DIR: another gate's cases.py (rust/scripts/fault-gate)
sys.path.insert(0, os.environ.get("CASES_DIR") or __file__.rsplit("/", 1)[0])
import cases as C
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
import gate_db
from served import served_by

SEED_DAY = time.strftime('%Y-%m-%d', time.gmtime())
caseset, RAILS, RUST, SEED_CMD, DB, RAILS_C = sys.argv[1:7]
HEADERS = ["content-type", "location", "cache-control", "link", "pragma"]
REDIS_DB = str(int(DB.rsplit("_", 1)[-1]) + 1) if DB.rsplit("_", 1)[-1].isdigit() else "3"
SKIP_TABLES = {"schema_migrations", "ar_internal_metadata", "switchman_shards"}

def seed():
    out = subprocess.check_output(SEED_CMD, shell=True, text=True, stderr=subprocess.DEVNULL)
    s = json.loads([l for l in out.splitlines() if l.startswith("{")][-1])
    # the seed wipes the DB; Rails caches the default developer key and accounts
    subprocess.run(["docker", "restart", RAILS_C], stdout=subprocess.DEVNULL, check=True)
    # a restarted container can come back on another address
    global RAILS, RUST
    rails_only = RAILS == RUST
    # A service fake can add a second, internal-only interface. Connect through the compose network.
    ip = subprocess.check_output(["docker", "inspect", "-f", '{{with index .NetworkSettings.Networks "canvas-lms_default"}}{{.IPAddress}}{{else}}{{range .NetworkSettings.Networks}}{{.IPAddress}} {{end}}{{end}}', RAILS_C], text=True).split()[0]
    RAILS = f"http://{ip}:3000"
    if rails_only:
        RUST = RAILS
    for _ in range(100):
        try: urllib.request.urlopen(RAILS + "/health_check", timeout=5); break
        except Exception: time.sleep(2)
    return s

def dump_db():
    return gate_db.pg_dump(DB, "--data-only", "--disable-triggers", *[f"--exclude-table=public.{t}" for t in gate_db.SKIP], text=False)

def restore_db(snap):
    wipe = (
        "SET session_replication_role = 'replica'; "
        "DO $$ DECLARE r record; hit int; BEGIN "
        "FOR r IN SELECT schemaname, tablename FROM pg_tables WHERE schemaname = 'public' "
        "AND tablename NOT IN ('schema_migrations','ar_internal_metadata','switchman_shards') LOOP "
        "EXECUTE format('SELECT 1 FROM %I.%I LIMIT 1', r.schemaname, r.tablename) INTO hit; "
        "IF hit IS NOT NULL THEN "
        "  EXECUTE format('DELETE FROM %I.%I', r.schemaname, r.tablename); "
        "END IF; "
        "END LOOP; "
        "END $$; "
        "SET session_replication_role = 'origin';"
    )
    subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", DB, "-q", "-c", wipe],
                   check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    if os.environ.get("RESET_USER_HEAP"):
        # DelayedNotification enumerates users in heap order. Empty pages left
        # by DELETE can assign different recipients the same message id.
        subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", DB,
                        "-q", "-c", "VACUUM FULL public.users"], check=True)
    subprocess.run(["docker", "exec", "-i", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", DB, "-q"],
                   input=snap, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    if os.environ.get("RESET_USER_HEAP"):
        subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", DB,
                        "-q", "-c", "ANALYZE public.users"], check=True)
    subprocess.run(["docker", "exec", "canvas-lms-redis-1", "redis-cli", "-n", REDIS_DB, "FLUSHDB"],
                   check=True, stdout=subprocess.DEVNULL)

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k): return None
opener = urllib.request.build_opener(NoRedirect)

def send(base, s, c):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Now": "2026-05-04T12:00:00.000000Z",
         "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Domain-Root-Account": str(s["root"]), "Accept": "text/html"}
    if c.who: h["X-Canvas-Test-Pseudonym"] = str(s[c.who + "_p"])
    h.update(c.headers)
    data = None
    if c.raw_body is not None:
        data = c.raw_body.encode("utf-8") if isinstance(c.raw_body, str) else c.raw_body
    elif c.form is not None:
        data = urllib.parse.urlencode(c.form, doseq=True).encode()
        h["Content-Type"] = "application/x-www-form-urlencoded"
    try: r = opener.open(urllib.request.Request(base + c.path, data=data, headers=h, method=c.method), timeout=120)
    except urllib.error.HTTPError as e: r = e
    return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read().decode("utf-8", "replace")

def norm(b):
    b = re.sub(r'(csrf|nonce|request_id|session_id|authenticity_token|page_view_id)(\\?"?\s*[:=]?\s*\\?"?)[A-Za-z0-9._~+/=%-]{5,}', r'\1 U', b)
    b = re.sub(r'content="[A-Za-z0-9+/=%_-]{40,}"', 'content="TOKEN"', b)
    # a JWT over a random page view id
    b = re.sub(r'page_view_token=[A-Za-z0-9._-]+', 'page_view_token=JWT', b)
    # the seed runs on the real clock and is redone before each side of a write
    b = re.sub(SEED_DAY + r'[T ][0-9:.]+Z?', 'SEEDTIME', b)
    b = re.sub(r'Unexpected error, ID: \d+', 'Unexpected error, ID: N', b)
    b = re.sub(r'"error_report_id":\s*\d+', '"error_report_id":N', b)
    return re.sub(r'\s+', ' ', b).strip()

def norm_body(ct, b):
    # `secure_params` is a JWT over the random lti_context_id
    s = re.sub(r'"secure_params":"[^"]*"', '"secure_params":"JWT"', UUID_RE.sub("UUID", norm(b)))
    if ct and "application/json" in ct:
        try:
            return json.dumps(json.loads(s), sort_keys=True, separators=(",", ":"))
        except Exception:
            pass
    return s

def rows(sql):
    if not sql: return ""
    return norm(subprocess.check_output(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", DB, "-At", "-c", sql], text=True))

def full_rows():
    """Every row of every table, as COPY lines, with masked columns:
    timestamps written at request time and ErrorReport's backtrace/env."""
    out = []
    table = None
    for line in dump_db().decode("utf-8", "replace").splitlines():
        if line.startswith("COPY "):
            table = line.split()[1]
        if line.startswith("\\restrict") or line.startswith("\\unrestrict") or line.startswith("--") or line.startswith("SET ") or line.startswith("SELECT pg_catalog"):
            continue
        line = NOW_MASK.sub("TS", line)
        if "\t" in line and ("inst.team:" in line or "Time#initialize" in line or "\targument out of range\t" in line):
            # an ErrorReport: the backtrace column, request and session ids differ by design
            cols = line.split("\t")
            cols[1] = "BACKTRACE"
            line = "\t".join(cols)
            line = re.sub(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}", "UUID", line)
            # Mime::Type#hash and the hostname are per process
            line = re.sub(r"hash: -?\d+", "hash: H", line)
            line = re.sub(r"hostname: '?[0-9a-f]+'?", "hostname: X", line)
        # random per create: lti_context_id and other uuids
        # (Psych quotes a uuid that reads as a number)
        line = UUID_RE.sub("UUID", line).replace("'UUID'", "UUID")
        if table == "public.page_views" and "\t" in line:
            # A fresh session identifier accompanies every page view.
            line = re.sub(r"^UUID\t[0-9a-f]{32}\t", "UUID\tSESSION\t", line)
        if table == "public.enrollments" and "\t" in line:
            cols = line.split("\t")
            if re.fullmatch(r"[A-Za-z0-9]{40}", cols[4]):
                cols[4] = "ENROLLMENT_UUID"
            line = "\t".join(cols)
        # A conference UUID also appears inside the serialized stream item.
        if table == "public.web_conferences" and "\t" in line:
            cols = line.split("\t")
            if re.fullmatch(r"[A-Za-z0-9]{40}", cols[14]):
                cols[14] = "CONFERENCE_UUID"
            line = "\t".join(cols)
        if table == "public.stream_items" and "conference_type:" in line:
            line = re.sub(r"(?<=uuid: )[A-Za-z0-9]{40}(?=\\n)", "CONFERENCE_UUID", line)
        if table == "public.attachments" and "\t" in line:
            # An attachment copy generates a fresh, 40-character verifier.
            cols = line.split("\t")
            if re.fullmatch(r"[A-Za-z0-9]{40}", cols[7]):
                cols[7] = "VERIFIER"
            line = "\t".join(cols)
        if table == "public.submissions" and "\t" in line:
            # Rails stamps the submissions a create builds with the real clock and a
            # random anonymous_id; Rust with the request clock (not zone related)
            line = re.sub(r"\d{4}-\d\d-\d\d \d\d:\d\d:\d\d(\.\d+)?", "TS", line)
            line = re.sub(r"\t[A-Za-z0-9]{5}\t", "\tANON\t", line)
        out.append(line)
    return sorted(out)

UUID_RE = re.compile(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")

NOW_MASK = re.compile(r"(?<!\d)" + time.strftime("%Y-%m-%d", time.gmtime()) + r" \d\d:\d\d:\d\d(\.\d+)?")

def compare(name, a, b, a2=None):
    probs = []
    if a[0] != b[0]: probs.append(f"status {a[0]} vs {b[0]}")
    probs += [f"{h}: {a[1].get(h)!r} vs {b[1].get(h)!r}" for h in HEADERS if a[1].get(h) != b[1].get(h)]
    x, y = norm_body(a[1].get("content-type"), a[2]), norm_body(b[1].get("content-type"), b[2])
    if x != y:
        i = next((i for i in range(min(len(x), len(y))) if x[i] != y[i]), min(len(x), len(y)))
        probs.append(f"body\n   R: {x[max(0, i - 200):i + 300]}\n   S: {y[max(0, i - 200):i + 300]}")
        # DUMP=dir: both bodies whole, for a full diff
        if os.environ.get("DUMP"):
            for side, body in (("rails", x), ("rust", y)):
                with open(os.path.join(os.environ["DUMP"], re.sub(r"\W+", "_", name) + "." + side), "w") as f:
                    f.write(body.replace("> <", ">\n<"))
    selfdiff = "" if a2 is None or (a2[0], norm_body(a2[1].get("content-type"), a2[2]), a2[1].get("location")) == (a[0], x, a[1].get("location")) else " (rails differs from itself)"
    print(("SAME " if not probs else "DIFF ") + name + f" [{a[0]} {a[1].get('location', '')}] [{served_by(b[1])}]" + selfdiff)
    for p in probs: print("   " + p)
    return not probs

ok = total = 0
s = seed()
cases = C.SETS[caseset](s)
# ONLY=a,b: just the cases whose name contains one of them
if os.environ.get("ONLY"):
    cases = [c for c in cases if any(w in c.name for w in os.environ["ONLY"].split(","))]
snap = dump_db() if any(c.write for c in cases) else None
dirty = False
for c in cases:
    total += 1
    if c.write:
        restore_db(snap); ra = send(RAILS, s, c); da = full_rows()
        restore_db(snap); rb = send(RUST, s, c); db = full_rows()
        same = compare(c.name, ra, rb)
        if da != db:
            from collections import Counter
            ca, cb = Counter(da), Counter(db)
            ea, eb = list((ca - cb).elements()), list((cb - ca).elements())
            print(f"   rows differ\n   R only: {sorted(ea)[:8]}\n   S only: {sorted(eb)[:8]}"); same = False
        ok += same
        dirty = True
    else:
        if dirty:
            restore_db(snap)
            dirty = False
        ra, ra2, rb = send(RAILS, s, c), send(RAILS, s, c), send(RUST, s, c)
        ok += compare(c.name, ra, rb, ra2)
print(f"{ok} of {total} identical")
