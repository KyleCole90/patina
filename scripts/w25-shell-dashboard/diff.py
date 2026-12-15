#!/usr/bin/env python3
"""Gate 1 driver (copy of rust/scripts/notify-c/diff.py that also compares
which cookies each side sets). Usage: diff.py CASESET RAILS_URL RUST_URL SEED_CMD DB RAILS_CONTAINER
Each case set in cases.py is a function (seed) -> list of Case. Read cases run
on one seed: Rails twice (to find fields that differ between Rails runs) and
Rust once. A write case snapshots the seeded DB once, restores it before each
side (Rails and Rust), and compares the rows its `rows` SQL selects."""
import json, os, re, subprocess, sys, tempfile, time, urllib.error, urllib.parse, urllib.request
# CASES_DIR: another gate's cases.py (rust/scripts/fault-gate)
sys.path.insert(0, os.environ.get("CASES_DIR") or __file__.rsplit("/", 1)[0])
import cases as C
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
from served import served_by
import gate_db

SEED_DAY = time.strftime('%Y-%m-%d', time.gmtime())
caseset, RAILS, RUST, SEED_CMD, DB, RAILS_C = sys.argv[1:7]
HEADERS = ["content-type", "location", "cache-control", "link", "pragma", "set-cookie-names"]
REDIS_DB = str(int(DB.rsplit("_", 1)[-1]) + 1) if DB.rsplit("_", 1)[-1].isdigit() else "3"

def seed():
    out = subprocess.check_output(SEED_CMD, shell=True, text=True, stderr=subprocess.DEVNULL)
    s = json.loads([l for l in out.splitlines() if l.startswith("{")][-1])
    # A fixture already installed before both servers started (including
    # servers with a second network for a fake service).
    if os.environ.get("PRESEEDED"):
        return s
    # the seed wipes the DB; Rails caches the default developer key and accounts
    subprocess.run(["docker", "restart", RAILS_C], stdout=subprocess.DEVNULL, check=True)
    # a restarted container can come back on another address
    global RAILS
    ip = subprocess.check_output(["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", RAILS_C], text=True).strip()
    RAILS = f"http://{ip}:3000"
    for _ in range(100):
        try: urllib.request.urlopen(RAILS + "/health_check", timeout=5); break
        except Exception: time.sleep(2)
    # Rust reads the default shard's id once per process
    if os.environ.get("RUST_C"):
        global RUST
        subprocess.run(["docker", "restart", os.environ["RUST_C"]], stdout=subprocess.DEVNULL, check=True)
        ip = subprocess.check_output(["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", os.environ["RUST_C"]], text=True).strip()
        RUST = f"http://{ip}:3000"
        for _ in range(100):
            try: urllib.request.urlopen(RUST + "/health_check", timeout=5); break
            except Exception: time.sleep(1)
    return s

def dump_db():
    return gate_db.snapshot(DB)


def restore_db(snap):
    # DELETE leaves dead tuples whose line pointers later pruning frees in no set
    # order. Vacuum before reloading so both servers see the same heap ordering
    # (User.where(id:) broadcasts read users in heap order).
    gate_db.restore(DB, "VACUUM;\n" + snap, REDIS_DB)


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k): return None
opener = urllib.request.build_opener(NoRedirect)

def send(base, s, c):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Now": C.NOW,
         "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Domain-Root-Account": str(s["root"]), "Accept": "text/html"}
    if c.who: h["X-Canvas-Test-Pseudonym"] = str(s[c.who + "_p"])
    h.update(c.headers)
    data = None
    if c.gql is not None:
        data = json.dumps(c.gql).encode()
        h["Content-Type"] = "application/json"
        h["X-Canvas-Test-Forgery"] = "0"
    elif c.raw_body is not None:
        data = c.raw_body.encode("utf-8") if isinstance(c.raw_body, str) else c.raw_body
    elif c.form is not None:
        data = urllib.parse.urlencode(c.form, doseq=True).encode()
        h["Content-Type"] = "application/x-www-form-urlencoded"
    try: r = opener.open(urllib.request.Request(base + c.path, data=data, headers=h, method=c.method), timeout=120)
    except urllib.error.HTTPError as e: r = e
    h = {k.lower(): v for k, v in r.headers.items()}
    h["set-cookie-names"] = ",".join(sorted(c.split("=", 1)[0] for c in r.headers.get_all("Set-Cookie") or []))
    return r.status, h, r.read().decode("utf-8", "replace")

def norm(b):
    b = re.sub(r'(csrf|nonce|request_id|session_id|authenticity_token|page_view_id)(\\?"?\s*[:=]?\s*\\?"?)[A-Za-z0-9._~+/=%-]{5,}', r'\1 U', b)
    b = re.sub(r'content="[A-Za-z0-9+/=%_-]{40,}"', 'content="TOKEN"', b)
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

def appended_jobs():
    """gate_db restores public only. Compare each side's new jobs on shard 126."""
    global last_id
    if last_id is None:
        return []
    sql = f"SELECT row_to_json(j) FROM canvas_test_shard_1.delayed_jobs j WHERE id>{last_id} ORDER BY id"
    remote = subprocess.check_output(["docker", "exec", "canvas-lms-postgres-1", "psql",
                                      "-U", "postgres", "-d", DB, "-At", "-c", sql], text=True)
    jobs = []
    for row in remote.splitlines():
        item = json.loads(row)
        last_id = item.pop("id")
        jobs.append(json.dumps(item, sort_keys=True))
    return jobs


def full_rows():
    """Every row of every table, as COPY lines, with masked columns:
    timestamps written at request time and ErrorReport's backtrace/env."""
    out = []
    table = None
    for line in dump_db().splitlines():
        if line.startswith("COPY "):
            table = line.split()[1]
        if line.startswith("\\restrict") or line.startswith("\\unrestrict") or line.startswith("--") or line.startswith("SET ") or line.startswith("SELECT pg_catalog"):
            continue
        line = re.sub(r"\d{4}-\d\d-\d\d \d\d:\d\d:\d\d(\.\d+)?", "TS", line) if NOW_MASK.search(line) else line
        if "\t" in line and ("inst.team:" in line or "Time#initialize" in line or "\targument out of range\t" in line):
            # an ErrorReport: the backtrace column, request and session ids differ by design
            cols = line.split("\t")
            cols[1] = "BACKTRACE"
            line = "\t".join(cols)
            line = re.sub(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}", "UUID", line)
            # Mime::Type#hash and the hostname are per process
            line = re.sub(r"hash: -?\d+", "hash: H", line)
            line = re.sub(r"hostname: '?[0-9a-f]+'?", "hostname: X", line)
        # the WAL position Rails stamps on materialized view jobs
        line = re.sub(r"xlog_location: [0-9A-F]+/[0-9A-F]+", "xlog_location: LSN", line)
        # random per create: lti_context_id and other uuids
        # (Psych quotes a uuid that reads as a number)
        line = UUID_RE.sub("UUID", line).replace("'UUID'", "UUID")
        if caseset == "merges" and table in ("public.users", "public.pseudonyms") and "\t" in line:
            parts = line.split("\t")
            if table == "public.users" and parts[0] == "26452" and re.fullmatch("[a-zA-Z0-9]{40}", parts[5]):
                parts[5] = "UUID40"
            if table == "public.pseudonyms" and parts[0] == "6" and re.fullmatch("[a-zA-Z0-9_-]{20}", parts[9]):
                parts[9] = "PERISHABLE20"
            line = "\t".join(parts)
        if table == "public.submissions" and "\t" in line:
            # Rails stamps the submissions a create builds with the real clock and a
            # random anonymous_id; Rust with the request clock (not zone related)
            line = re.sub(r"\d{4}-\d\d-\d\d \d\d:\d\d:\d\d(\.\d+)?", "TS", line)
            line = re.sub(r"\t[A-Za-z0-9]{5}\t", "\tANON\t", line)
        out.append(f"{(table or '').replace('versions_0', 'versions')}|{line}" if "\t" in line and table else line)
    return sorted(out + appended_jobs())

UUID_RE = re.compile(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")

NOW_MASK = re.compile(time.strftime("%Y-%m-%d", time.gmtime()) + "|error_reports|backtrace")

def compare(name, a, b, a2=None):
    probs = []
    if os.environ.get("REQUIRE_RUST") and served_by(b[1]) != "rust":
        probs.append("not served by Rust")
    if a[0] != b[0]: probs.append(f"status {a[0]} vs {b[0]}")
    probs += [f"{h}: {a[1].get(h)!r} vs {b[1].get(h)!r}" for h in HEADERS if a[1].get(h) != b[1].get(h)]
    x, y = norm_body(a[1].get("content-type"), a[2]), norm_body(b[1].get("content-type"), b[2])
    if x != y:
        i = next((i for i in range(min(len(x), len(y))) if x[i] != y[i]), min(len(x), len(y)))
        probs.append(f"body\n   R: {x[max(0, i - 200):i + 300]}\n   S: {y[max(0, i - 200):i + 300]}")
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
last_id = int(rows("SELECT coalesce(max(id),0) FROM canvas_test_shard_1.delayed_jobs")) if caseset == "merges" else None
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
            print(f"   rows differ\n   R only: {sorted(ea)[:12]}\n   S only: {sorted(eb)[:12]}"); same = False
        ok += same
        dirty = True
    else:
        if dirty:
            restore_db(snap)
            dirty = False
        ra, ra2, rb = send(RAILS, s, c), send(RAILS, s, c), send(RUST, s, c)
        ok += compare(c.name, ra, rb, ra2)
print(f"{ok} of {total} identical")
if os.environ.get("REQUIRE_RUST"):
    sys.exit(ok != total)
