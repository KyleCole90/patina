#!/usr/bin/env python3
"""probe.py CASES.py [filter] — run each case on Rails (SLOT) and, when the
Rust server is up, on Rust; print both. CASES.py defines CASES = [(label, rsfile, DOCCONST, vars, pid)]
and may use S (gx_7.json) and O (oc/seed.json)."""
import json, re, sys, subprocess, urllib.request, urllib.error, os
from datetime import datetime, timezone
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "../.."))
from served import rust_served
import gate_db
WT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../../crates/web-graphql/src/routes/graphql/")
D = os.environ.get("GQLB_DIR", "/scratch/wave22/graphql/")
SLOT = os.environ.get("SLOT", "5")
S = json.load(open(D + f"gx_{SLOT}.json"))
B = json.load(open(D + f"gb_{SLOT}.json")) if os.path.exists(D + f"gb_{SLOT}.json") else {}
O = {}
def ip(n):
    r = subprocess.run(["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}} {{end}}", n], capture_output=True, text=True)
    return r.stdout.split()[0] if r.returncode == 0 and r.stdout.split() else None
_docs = {}
def doc(f, name):
    if (f, name) not in _docs:
        src = open(WT + f).read()
        m = re.search(r'const ' + name + r': &str = r#"(.*?)"#;', src, re.S)
        if m: _docs[(f, name)] = m.group(1)
        else:
            inc = re.search(r'const ' + name + r': &str =\s*include_str!\("(.*?)"\);', src).group(1)
            _docs[(f, name)] = open(WT + inc).read()
    return _docs[(f, name)]
def send(base, pid, d, v, op=None):
    body = {"query": d, "variables": v}
    if op or OP_NAME: body["operationName"] = op or OP_NAME
    h = {"Host": "www.example.com", "Content-Type": "application/json", "Accept": "application/json", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "0",
         "X-Canvas-Test-Now": "2026-05-04T12:00:00.000000Z", "X-Canvas-Test-Time-Frozen": "1"}
    if pid: h["X-Canvas-Test-Pseudonym"] = str(pid)
    if TOKEN: h["Authorization"] = f"Bearer {TOKEN}"
    req = urllib.request.Request(f"http://{base}:3000{PATH}", data=json.dumps(body).encode(), method="POST", headers=h)
    try:
        with urllib.request.urlopen(req, timeout=120) as r: return r.status, r.read().decode(), r.headers
    except urllib.error.HTTPError as e: return e.code, e.read().decode(), e.headers
def norm(b):
    if "normalize" in ns: b = ns["normalize"](b)
    try: v = json.loads(b)
    except Exception: return b
    if isinstance(v, dict) and "error_report_id" in v: v["error_report_id"] = "<id>"
    # OutcomeAlignmentLoader appends Ruby String#hash, seeded per process.
    # Keep the assignment, module, quiz items and all other fields intact.
    return re.sub(r'("_id": "E_\d+_IH_)-?\d+(?=(?:_\d+)?")', r'\1<hash>', json.dumps(v))
ns = {"S": S, "B": B, "O": O, "json": json}
if sys.argv[1] != "--snap": exec(open(sys.argv[1]).read(), ns)
flt = sys.argv[2] if len(sys.argv) > 2 else ""
rails = ip(f"canvas-test-server-{SLOT}"); rust = None if os.environ.get("RAILS_ONLY") else ip(f"canvas-rust-test-server-{SLOT}")
DB = f"canvas_test_{SLOT}"; REDIS = str(int(SLOT) + 1)
SNAP = D + f"seed_{SLOT}.sql"  # written by `probe.py --snap` right after seeding
snap = open(SNAP).read() if os.path.exists(SNAP) else None
if sys.argv[1] == "--snap":
    open(SNAP, "w").write(gate_db.snapshot(DB)); sys.exit(0)
def rows():
    return gate_db.tables(gate_db.snapshot(DB))
def psql(sql):
    if sql: subprocess.run(["docker", "exec", "-i", gate_db.PG, "psql", "-U", "postgres", "-d", DB, "-q", "-v", "ON_ERROR_STOP=1"], input=sql, text=True, check=True, stdout=subprocess.DEVNULL)
PRE = ""
def run_write(base, pid, d, v):
    gate_db.restore(DB, snap, REDIS); psql(PRE)
    r = send(base, pid, d, v)
    return r, rows()
SEED_TS = datetime.fromtimestamp(os.path.getmtime(SNAP), timezone.utc).strftime("%Y-%m-%d %H:%M:%S") if os.path.exists(SNAP) else "9"
UUID = re.compile(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")
TS = re.compile(r"\d{4}-\d\d-\d\d \d\d:\d\d:\d\d(?:\.\d+)?")
seed_rows = gate_db.tables(snap or "")
seed_submission_ids = {r.split("\t", 1)[0] for r in seed_rows.get("submissions", ("", []))[1]}
def mask(table, cols, row):
    if table == "error_reports" and (TOKEN or ns.get("compare_reports")):
        # Container identity, the VM's randomized MIME hash and the Ruby
        # backtrace differ. Compare the filtered request and route params.
        fields = row.split("\t")
        names = cols.split(", ")
        fields[names.index("backtrace")] = "<backtrace>"
        # Object addresses vary across Ruby processes.
        for column in ("message", "data"):
            j = names.index(column)
            fields[j] = re.sub(r"(#<(?:Inbox::Entities::InboxSettings|ContentTag):)0x[0-9a-f]+", r"\1<address>", fields[j])
        i = names.index("data")
        fields[i] = re.sub(r"(\\n  hash: )-?\d+", r"\1<hash>", fields[i])
        fields[i] = re.sub(r"(\\nhostname: )[a-f0-9]+", r"\1<host>", fields[i])
        row = "\t".join(fields)
    # The materialized view job records the primary's current WAL position.
    if table == "delayed_jobs":
        row = re.sub(r"(:xlog_location: )[0-9A-F]+/[0-9A-F]+(?=\\n)", r"\1<lsn>", row)
    # CanvasSlug creates independent random 40-character identifiers for
    # group and membership records. Keep malformed or missing UUIDs visible.
    if ns.get("group_uuids") and table in ("groups", "group_memberships"):
        fields = row.split("\t")
        i = cols.split(", ").index("uuid")
        if re.fullmatch(r"[A-Za-z0-9]{40}", fields[i]):
            fields[i] = "<group-uuid>"
        row = "\t".join(fields)
    # Assignment creation chooses a fresh 5-character submission anonymous_id.
    # Preserve existing ids and check the shape of each generated one.
    if table == "submissions":
        fields = row.split("\t")
        anon = cols.split(", ").index("anonymous_id")
        if fields[0] not in seed_submission_ids and re.fullmatch("[A-Za-z0-9]{5}", fields[anon]):
            fields[anon] = "<anonymous_id>"
            row = "\t".join(fields)
    # random uuids, and wall-clock times written after the seed (each side runs at its own moment)
    now = datetime.now(timezone.utc).strftime("%Y-%m-%d %H:%M:%S")
    return TS.sub(lambda m: "<now>" if SEED_TS < m.group(0)[:19] <= now else m.group(0), UUID.sub("<uuid>", row).replace("'<uuid>'", "<uuid>"))
def db_diff(a, b):
    a = {t: (c, sorted(mask(t, c, row) for row in r)) for t, (c, r) in a.items()}
    b = {t: (c, sorted(mask(t, c, row) for row in r)) for t, (c, r) in b.items()}
    out = []
    for t in sorted(set(a) | set(b)):
        if a.get(t) != b.get(t):
            ra, rb = set(a.get(t, ("", []))[1]), set(b.get(t, ("", []))[1])
            if os.environ.get("FULL"):
                import difflib
                if t == "error_reports":
                    for source, db, delta in (("rails", a, ra - rb), ("rust", b, rb - ra)):
                        for row in sorted(delta):
                            report = dict(zip(db[t][0].split(", "), row.split("\t")))
                            out.append(f"    {source} error: {report.get('category')} {report.get('message')}")
                for x, y in zip(sorted(ra - rb), sorted(rb - ra)):
                    xs, ys = x.split("\t"), y.split("\t")
                    out.append(f"  table {t} row {xs[0]}:")
                    for i, (cx, cy) in enumerate(zip(xs, ys)):
                        if cx != cy:
                            if len(cx) > 200 or len(cy) > 200:
                                d = [l for l in difflib.unified_diff(cx.split("\\n"), cy.split("\\n"), lineterm="", n=1)][2:]
                                out.append(f"    col {i}: " + " | ".join(d)[:1500])
                            else:
                                out.append(f"    col {i}: rails {cx!r} rust {cy!r}")
                extra = abs(len(ra - rb) - len(rb - ra))
                if extra or not (ra - rb) or not (rb - ra):
                    out.append(f"  table {t}: rails-only {sorted(ra - rb)[:3]} rust-only {sorted(rb - ra)[:3]}"[:2000])
            else:
                out.append(f"  table {t}: rails-only {sorted(ra - rb)[:3]} rust-only {sorted(rb - ra)[:3]}")
    return out
ok = bad = served = 0
for c in ns["CASES"]:
    label, f, name, v, pid = c[:5]
    if flt not in label: continue
    d = doc(f, name) if f else name
    write = len(c) > 5 and c[5] == "w"
    PRE = c[6] if len(c) > 6 else ""
    PATH = c[8] if len(c) > 8 else "/api/graphql"
    TOKEN = c[9] if len(c) > 9 else None
    OP_NAME = c[7] if len(c) > 7 else None
    if write and not rust:
        gate_db.restore(DB, snap, REDIS); psql(PRE)
        rs, rb, _ = send(rails, pid, d, v); gate_db.restore(DB, snap, REDIS)
        print(f"RAILS {label}: {rs} {norm(rb)[:int(os.environ.get('W','500'))]}"); continue
    if write:
        (rs, rb, rh), ra = run_write(rails, pid, d, v)
        (us, ub, uh), ua = run_write(rust, pid, d, v)
        gate_db.restore(DB, snap, REDIS)
        dd = db_diff(ra, ua)
        by = rust_served(uh); served += bool(by)
        if rs != us or rh.get("Content-Type") != uh.get("Content-Type") or norm(rb) != norm(ub) or dd:
            bad += 1; print(f"DIFF {label} ({'rust' if by else 'rails'}): {rs} vs {us}\n  rails {norm(rb)[:int(os.environ.get("W","500"))]}\n  rust  {norm(ub)[:int(os.environ.get("W","500"))]}"); print("\n".join(dd))
        else:
            ok += 1; print(f"OK   {label} ({'rust' if by else 'rails'}) {rs} DB same {norm(rb)[:int(os.environ.get("OKW","160"))]}")
        continue
    rs, rb, rh = send(rails, pid, d, v)
    if not rust:
        print(f"RAILS {label}: {rs} {norm(rb)[:int(os.environ.get("W","500"))]}"); continue
    us, ub, uh = send(rust, pid, d, v)
    by = rust_served(uh); served += bool(by)
    if rs != us or rh.get("Content-Type") != uh.get("Content-Type") or norm(rb) != norm(ub):
        bad += 1; print(f"DIFF {label} ({'rust' if by else 'rails'}): {rs} vs {us}\n  rails {norm(rb)[:int(os.environ.get("W","500"))]}\n  rust  {norm(ub)[:int(os.environ.get("W","500"))]}")
    else:
        ok += 1; print(f"OK   {label} ({'rust' if by else 'rails'}) {rs} {norm(rb)[:int(os.environ.get("OKW","160"))]}")
if rust: print(f"SUMMARY: {ok}/{ok+bad} identical, {served} served by Rust")
