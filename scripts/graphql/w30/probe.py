#!/usr/bin/env python3
"""w30 replay gate: probe.py CASES.py [filter]

Sends each case to Rails and to Rust on slot $SLOT (default 1) and compares
status and body (key order included). A write case ("w") runs on each server
from the same restored seed and also diffs every public table.

CASES.py defines CASES = [(label, doc, vars, pid[, "w"[, sql]])] and may
set CLUSTER = [table, ...] (see run_write); doc is
UI("Name", "apollo"|"plain"[, variant]) for a document from the UI inventory
(docs.json from coverage/extract.py), a document text, or a dict sent as
the raw JSON body. It may use S, the
seed ids (gx_$SLOT.json from w30/seed.rb).
Env: W30_DIR (out dir holding gx_/seed_ files and docs.json), RAILS_ONLY=1.
"""
import datetime, json, os, re, subprocess, sys, urllib.error, urllib.request
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "../.."))
import gate_db
from served import rust_served

D = os.environ.get("W30_DIR", "/scratch/wave30/graphql-coverage/out/")
SLOT = os.environ.get("SLOT", "1")
S = json.load(open(os.path.join(D, f"gx_{SLOT}.json")))
if __name__ == "__main__":
    DOCS = json.load(open(os.path.join(D, "docs.json")))
NOW = "2026-12-12T12:00:00Z"


def UI(name, form="plain", variant=""):
    for x in DOCS:
        if x["name"] == name and x["variant"] == variant:
            return x["apollo_doc" if form == "apollo" else "doc"]
    raise KeyError(name)


def ip(n):
    r = subprocess.run(["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}} {{end}}", n],
                       capture_output=True, text=True)
    return r.stdout.split()[0] if r.returncode == 0 and r.stdout.split() else None


def send(base, pid, d, v):
    # a dict doc is the raw request body (persisted and malformed requests)
    body = d if isinstance(d, dict) else {"query": d, "variables": v}
    m = isinstance(d, str) and re.search(r"^\s*(?:query|mutation)\s+(\w+)", d)
    if m:
        body["operationName"] = m.group(1)
    h = {"Host": "www.example.com", "Content-Type": "application/json", "Accept": "application/json",
         "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "0", "X-Canvas-Test-Now": NOW,
         "X-Canvas-Test-Time-Frozen": "1"}
    if pid:
        h["X-Canvas-Test-Pseudonym"] = str(pid)
    req = urllib.request.Request(f"http://{base}:3000/api/graphql", data=json.dumps(body).encode(),
                                 method="POST", headers=h)
    try:
        with urllib.request.urlopen(req, timeout=120) as r:
            return r.status, r.read().decode(), r.headers
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode(), e.headers
    except (ConnectionError, OSError) as e:  # a panicking handler drops the connection
        return 0, f"<{type(e).__name__}>", {}


def norm(b):
    try:
        v = json.loads(b)
    except Exception:
        return b
    if isinstance(v, dict) and "error_report_id" in v:
        v["error_report_id"] = "<id>"
    return json.dumps(v)


DB = f"canvas_test_{SLOT}"
REDIS = str(int(SLOT) + 1)
SNAP = os.path.join(D, f"seed_{SLOT}.sql")
snap = open(SNAP).read()
SEED_TS = datetime.datetime.fromtimestamp(os.path.getmtime(SNAP), datetime.timezone.utc).strftime("%Y-%m-%d %H:%M:%S")
UUID = re.compile(r"(')?([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})(?(1)')")
# Psych single-quotes a YAML string that starts like an invalid octal number
PSYCH_QUOTED = re.compile(r"0[0-7]*[89]")


def mask_uuid(m):
    """A random uuid becomes <uuid> only where its YAML quoting is the one
    Psych gives that uuid, so a wrongly quoted (or unquoted) uuid still diffs."""
    quoted, u = m.group(1) is not None, m.group(2)
    yaml_scalar = m.string[max(0, m.start() - 2):m.start()] in (": ", "- ")
    want = bool(PSYCH_QUOTED.match(u)) and yaml_scalar
    return "<uuid>" if quoted == want else m.group(0)
TS = re.compile(r"\d{4}-\d\d-\d\d \d\d:\d\d:\d\d(?:\.\d+)?")
# random 40-char tokens (attachments.uuid, courses.uuid)
TOKEN = re.compile(r"(?<![A-Za-z0-9])[A-Za-z0-9]{40}(?![A-Za-z0-9])")


def psql(sql):
    if sql:
        subprocess.run(["docker", "exec", "-i", gate_db.PG, "psql", "-U", "postgres", "-d", DB, "-q",
                        "-v", "ON_ERROR_STOP=1"], input=sql, text=True, check=True, stdout=subprocess.DEVNULL)


XLOG = re.compile(r":xlog_location: [0-9A-F]+/[0-9A-F]+")
# random per insert: Submission#anonymous_id
RANDOM_COLS = {"submissions": ("anonymous_id",), "error_reports": ("backtrace",)}
# per process in an ErrorReport's data: Ruby's Mime::Type#hash, the host, the pid
PROCESS = re.compile(r"(\\n  hash: |\\nhostname: |\\npid: )[^\\]*")


def mask(row, table="", cols=""):
    # random uuids, WAL positions, random columns, and wall-clock times after
    # the seed that no request froze
    if table in RANDOM_COLS:
        names, vals = cols.split(", "), row.split("\t")
        for c in RANDOM_COLS[table]:
            if c in names and names.index(c) < len(vals):
                vals[names.index(c)] = "<random>"
        row = "\t".join(vals)
    if table == "error_reports":
        row = PROCESS.sub(lambda m: m.group(1) + "<process>", row)
    row = XLOG.sub(":xlog_location: <xlog>", UUID.sub(mask_uuid, row))
    return TS.sub(lambda m: "<now>" if m.group(0)[:19] > SEED_TS and not m.group(0).startswith("2026-12-12")
                  else m.group(0), TOKEN.sub("<token>", row))


def first_diff(a, b, path="$"):
    """The first JSON path where two response bodies differ, with both values."""
    if type(a) is not type(b):
        return f"{path}: {json.dumps(a)[:200]} vs {json.dumps(b)[:200]}"
    if isinstance(a, dict):
        if list(a) != list(b):
            return f"{path} keys: {list(a)} vs {list(b)}"
        return next((r for k in a if (r := first_diff(a[k], b[k], f"{path}.{k}"))), None)
    if isinstance(a, list):
        if len(a) != len(b):
            return f"{path} len {len(a)} vs {len(b)}: {json.dumps(a)[:200]} vs {json.dumps(b)[:200]}"
        return next((r for i, (x, y) in enumerate(zip(a, b)) if (r := first_diff(x, y, f"{path}[{i}]"))), None)
    return None if a == b else f"{path}: {json.dumps(a)[:200]} vs {json.dumps(b)[:200]}"


def body_diff(a, b):
    try:
        return first_diff(json.loads(norm(a)), json.loads(norm(b)))
    except Exception:
        return None


def first_diff(a, b, path="$"):
    """The first JSON path where two response bodies differ, with both values."""
    if type(a) is not type(b):
        return f"{path}: {json.dumps(a)[:200]} vs {json.dumps(b)[:200]}"
    if isinstance(a, dict):
        if list(a) != list(b):
            return f"{path} keys: {list(a)} vs {list(b)}"
        return next((r for k in a if (r := first_diff(a[k], b[k], f"{path}.{k}"))), None)
    if isinstance(a, list):
        if len(a) != len(b):
            return f"{path} len {len(a)} vs {len(b)}: {json.dumps(a)[:200]} vs {json.dumps(b)[:200]}"
        return next((r for i, (x, y) in enumerate(zip(a, b)) if (r := first_diff(x, y, f"{path}[{i}]"))), None)
    return None if a == b else f"{path}: {json.dumps(a)[:200]} vs {json.dumps(b)[:200]}"


def body_diff(a, b):
    try:
        return first_diff(json.loads(norm(a)), json.loads(norm(b)))
    except Exception:
        return None


def db_diff(a, b):
    a = {t: (c, sorted(mask(x, t, c) for x in r)) for t, (c, r) in a.items()}
    b = {t: (c, sorted(mask(x, t, c) for x in r)) for t, (c, r) in b.items()}
    out = []
    for t in sorted(set(a) | set(b)):
        if a.get(t) != b.get(t):
            ra, rb = set(a.get(t, ("", []))[1]), set(b.get(t, ("", []))[1])
            out.append(f"  table {t}: rails-only {sorted(ra - rb)[:3]} rust-only {sorted(rb - ra)[:3]}")
    return out


COPY_ESC = re.compile(r"\\(.)")
YAML_SEEN = set()


def dump_yaml(side, tables):
    """YAML_DUMP=file: append each YAML column value the case left (JSON lines)
    for rust/scripts/yaml-fuzz/roundtrip.rb."""
    path = os.environ.get("YAML_DUMP")
    if not path:
        return
    esc = {"n": "\n", "t": "\t", "r": "\r", "b": "\b", "f": "\f", "v": "\v"}
    with open(path, "a") as f:
        for t, (cols, rows) in tables.items():
            for r in rows:
                for c, v in zip(cols.split(", "), r.split("\t")):
                    if v.startswith("---") and (side, t, c, v) not in YAML_SEEN:
                        YAML_SEEN.add((side, t, c, v))
                        y = COPY_ESC.sub(lambda m: esc.get(m.group(1), m.group(1)), v)
                        f.write(json.dumps({"case": CUR, "side": side, "table": t, "col": c, "y": y}) + "\n")


def run_write(base, pid, d, v, pre):
    gate_db.restore(DB, snap, REDIS)
    # DELETE + COPY leaves each run's heap layout to the free space map, and an
    # unordered read (Rails' `all_enrollments`) follows it: rewrite the case
    # file's CLUSTER tables in key order so both servers start from one layout.
    psql("".join(f"CLUSTER {t} USING {t}_pkey;\n" for t in ns.get("CLUSTER", [])))
    psql(pre)
    r = send(base, pid, d, v)
    tables = gate_db.tables(gate_db.snapshot(DB))
    dump_yaml("rails" if base == rails else "rust", tables)
    return r, tables


if __name__ == "__main__":
    ns = {"S": S, "UI": UI, "json": json, "DOCS": DOCS, "__file__": os.path.abspath(sys.argv[1])}
    exec(open(sys.argv[1]).read(), ns)
    flt = sys.argv[2] if len(sys.argv) > 2 else ""
    W = int(os.environ.get("W", "500"))
    rails = ip(f"canvas-test-server-{SLOT}")
    rust = None if os.environ.get("RAILS_ONLY") else ip(f"canvas-rust-test-server-{SLOT}")
    ok = bad = served = 0
    for c in ns["CASES"]:
        label, d, v, pid = c[:4]
        if flt not in label:
            continue
        CUR = label
        write = len(c) > 4 and c[4] == "w"
        pre = c[5] if len(c) > 5 else ""
        if write:
            (rs, rb, _), ra = run_write(rails, pid, d, v, pre)
            if not rust:
                print(f"RAILS {label}: {rs} {norm(rb)[:W]}")
                continue
            (us, ub, uh), ua = run_write(rust, pid, d, v, pre)
            dd = db_diff(ra, ua)
        else:
            psql(pre)
            rs, rb, _ = send(rails, pid, d, v)
            if not rust:
                print(f"RAILS {label}: {rs} {norm(rb)[:W]}")
                continue
            us, ub, uh = send(rust, pid, d, v)
            dd = []
        by = rust_served(uh)
        served += bool(by)
        who = "rust" if by else "rails"
        if rs != us or norm(rb) != norm(ub) or dd:
            bad += 1
            print(f"DIFF {label} ({who}): {rs} vs {us}\n  first {body_diff(rb, ub)}\n  rails {norm(rb)[:W]}\n  rust  {norm(ub)[:W]}")
            print("\n".join(dd))
        else:
            ok += 1
            print(f"OK   {label} ({who}) {rs}{' DB same' if write else ''} {norm(rb)[:160]}")
    if any(len(c) > 4 and c[4] == "w" for c in ns["CASES"]):
        gate_db.restore(DB, snap, REDIS)
    if rust:
        print(f"SUMMARY: {ok}/{ok + bad} identical, {served} served by Rust")
    sys.exit(1 if bad else 0)
