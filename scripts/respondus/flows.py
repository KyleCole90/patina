#!/usr/bin/env python3
"""Gate 1 driver for respondus: SOAP flows sent to Rails and to Rust.
Usage: flows.py RAILS_URL RUST_URL SEED_CMD DB
Each flow runs on a restored snapshot of the seeded DB (Redis flushed),
once per side, and compares every step's status, headers and body byte
for byte, plus the full DB diff. SHOW_WRITES=1 prints what Rails wrote.
ONLY=regex picks flows."""
import json, os, re, subprocess, sys, urllib.error, urllib.request
_HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, _HERE)
sys.path.insert(0, os.path.dirname(_HERE))
import cases as C
from soap import envelope
try:
    from served import served_by
except Exception:
    served_by = None

RAILS, RUST, SEED_CMD, DB = sys.argv[1:5]
NOW = os.environ.get("TEST_NOW", "2026-12-05T12:00:00.000000Z")
HEADERS = ["content-type", "etag", "cache-control", "pragma", "allow", "content-length"]
PG = "canvas-lms-postgres-1"


def seed():
    out = subprocess.check_output(SEED_CMD, shell=True, text=True, stderr=subprocess.DEVNULL)
    return json.loads([l for l in out.splitlines() if l.startswith("{")][-1])


def redis_db():
    return str(int(re.search(r'(\d+)$', DB).group(1)) + 1)


def snapshot_db():
    raw = subprocess.check_output(["docker", "exec", PG, "pg_dump", "-U", "postgres", "-d", DB, "--data-only", "--schema=public",
                                   "--exclude-table=public.schema_migrations", "--exclude-table=public.ar_internal_metadata",
                                   "--exclude-table=public.switchman_shards"], text=True, stderr=subprocess.DEVNULL)
    return re.sub(r'COPY public\.\S+ \([^)]+\) FROM stdin;\n\\\.\n\n?', '', raw)


def restore_db(snap):
    trunc = ("SET session_replication_role = 'replica';\n"
             "DO $$ DECLARE r record; has_rows boolean; BEGIN "
             "FOR r IN SELECT schemaname, tablename FROM pg_tables WHERE schemaname = 'public' "
             "AND tablename NOT IN ('schema_migrations','ar_internal_metadata','switchman_shards') LOOP "
             "EXECUTE format('SELECT EXISTS (SELECT 1 FROM %I.%I LIMIT 1)', r.schemaname, r.tablename) INTO has_rows; "
             "IF has_rows THEN EXECUTE format('DELETE FROM %I.%I', r.schemaname, r.tablename); END IF; "
             "END LOOP; END $$;\n")
    subprocess.run(["docker", "exec", "-i", PG, "psql", "-U", "postgres", "-d", DB, "-q", "-v", "ON_ERROR_STOP=1"],
                   input=trunc + snap + "\nSET session_replication_role = 'origin';\n", text=True, stdout=subprocess.DEVNULL, check=True)
    subprocess.run(["docker", "exec", "canvas-lms-redis-1", "redis-cli", "-n", redis_db(), "FLUSHDB"], stdout=subprocess.DEVNULL, check=True)


def redis_dump():
    db = redis_db()
    keys = subprocess.run(["docker", "exec", "canvas-lms-redis-1", "redis-cli", "-n", db, "--scan"], capture_output=True, text=True).stdout.split()
    out = {}
    for k in sorted(keys):
        if not re.match(r'(login_attempts|successful_logins):', k):
            continue
        v = subprocess.run(["docker", "exec", "canvas-lms-redis-1", "redis-cli", "-n", db, "hgetall", k], capture_output=True, text=True).stdout
        out[k] = v.split()
    return out


def dump_tables(raw=None):
    raw = raw if raw is not None else snapshot_db()
    out = {}
    for m in re.finditer(r'COPY public\.(\S+) \(([^)]+)\) FROM stdin;\n(.*?)\\\.\n', raw, re.S):
        out[m.group(1)] = (m.group(2), sorted(m.group(3).splitlines()))
    return out


MASK = {"uuid", "request_context_id"}


def masked(cols, lines):
    names = [c.strip().strip('"') for c in cols.split(",")]
    idx = [i for i, n in enumerate(names) if n in MASK]
    out = []
    for l in lines:
        f = l.split("\t")
        for i in idx:
            if i < len(f):
                f[i] = "M"
        # error_reports.data carries the request's random id, and the proxy
        # adds X-Forwarded-For to the env it records
        line = re.sub(r"request_id: [0-9a-f-]{36}", "request_id: M", "\t".join(f))
        out.append(re.sub(r"HTTP_X_FORWARDED_FOR: [^\\]*\\n", "", line))
    return sorted(out)


def full_diff(ta, tb, la="R", lb="S"):
    probs = []
    for t in sorted(set(ta) | set(tb)):
        cols = ta.get(t, ("", []))[0] or tb.get(t, ("", []))[0]
        xa, xb = masked(cols, ta.get(t, ("", []))[1]), masked(cols, tb.get(t, ("", []))[1])
        if xa != xb and len(xa) == len(xb) == 1:
            names = [c.strip().strip('"') for c in cols.split(",")]
            fa, fb = xa[0].split("\t"), xb[0].split("\t")
            cs = [f"{n}: {a[next((i for i,(x,y) in enumerate(zip(a,b)) if x!=y),0)-80:][:300]!r} vs {b[next((i for i,(x,y) in enumerate(zip(a,b)) if x!=y),0)-80:][:300]!r}" for n, a, b in zip(names, fa, fb) if a != b]
            probs.append(f"table {t} row differs in " + "\n        ".join(cs))
        elif xa != xb:
            probs.append(f"table {t} ({cols[:300]}):\n      {la}: {[l for l in xa if l not in xb][:3]}\n      {lb}: {[l for l in xb if l not in xa][:3]}")
    return probs


class Side:
    def __init__(self, base, s):
        self.base, self.s, self.log = base, s, []

    def raw(self, body, ct="application/soap+xml", method="POST", path="/api/respondus/soap", headers=None):
        h = {"Host": "www.example.com", "X-Canvas-Test-Now": NOW, "X-Canvas-Test-Time-Frozen": "1",
             "X-Canvas-Test-Domain-Root-Account": str(self.s["root"]), "User-Agent": "respondus-gate1"}
        if ct is not None:
            h["Content-Type"] = ct
        h.update(headers or {})
        data = body if isinstance(body, bytes) or body is None else body.encode()
        try:
            r = urllib.request.urlopen(urllib.request.Request(self.base + path, data=data, headers=h, method=method), timeout=120)
        except urllib.error.HTTPError as e:
            r = e
        hd = {k.lower(): v for k, v in r.headers.items()}
        hd["set-cookie-names"] = sorted({c.partition("=")[0].strip() for c in (r.headers.get_all("Set-Cookie") or [])})
        res = (r.status, hd, r.read().decode("utf-8", "replace"))
        self.log.append((f"{method} {path}", res))
        return res

    def call(self, method, params, refs=(), **kw):
        """Send one SOAP call; returns (errorStatus, context, body)."""
        st, _, b = self.raw(envelope(method, params, refs), **kw)
        es = re.search(r'<errorStatus xsi:type="xsd:string">([^<]*)<', b)
        cx = re.search(r'<context xsi:type="xsd:string">([^<]*)<', b)
        return (es.group(1) if es else None), (cx.group(1) if cx else ""), b


def compare(a, b):
    probs = []
    if a[0] != b[0]:
        probs.append(f"status {a[0]} vs {b[0]}")
    for h in HEADERS + ["set-cookie-names"]:
        if a[1].get(h) != b[1].get(h):
            probs.append(f"{h}: {a[1].get(h)!r} vs {b[1].get(h)!r}")
    x, y = a[2], b[2]
    if a[0] >= 500 and b[0] >= 500:
        # error pages carry request ids; compare their text only
        x = re.sub(r'[0-9a-f-]{36}|\d{5,}', 'N', re.sub(r'\s+', ' ', x))
        y = re.sub(r'[0-9a-f-]{36}|\d{5,}', 'N', re.sub(r'\s+', ' ', y))
    if x != y:
        i = next((i for i in range(min(len(x), len(y))) if x[i] != y[i]), min(len(x), len(y)))
        probs.append(f"body\n      R: {x[max(0, i - 200):i + 300]!r}\n      S: {y[max(0, i - 200):i + 300]!r}")
    who = f" ({served_by(b[1])})" if served_by else ""
    return probs, who


s = seed()
# the seed replaced rows Rails caches (special accounts): one reset request
# clears them before the SOAP flows, which carry no reset header
try:
    urllib.request.urlopen(urllib.request.Request(RAILS + "/", headers={"X-Canvas-Test-Reset": "1"}), timeout=120)
except urllib.error.HTTPError:
    pass
flows = C.flows(s)
if os.environ.get("ONLY"):
    flows = [f for f in flows if re.search(os.environ["ONLY"], f[0])]
snap = snapshot_db()
base_tables = dump_tables(snap)
ok = 0
for name, flow in flows:
    runs = {}
    sides = (("rails", RAILS),) if RUST == "-" else (("rails", RAILS), ("rust", RUST))
    for side, base in sides:
        restore_db(snap)
        sd = Side(base, s)
        flow(sd)
        runs[side] = (sd.log, dump_tables(), redis_dump())
    if RUST == "-":
        print("RAILS " + name + "  " + " ".join(str(r[0]) for _, r in runs["rails"][0]))
        for st, r in runs["rails"][0]:
            es = re.findall(r'<(errorStatus|itemID|fileName)[^>]*>([^<]*)<', r[2])
            print("    " + str(r[0]) + " " + (repr(es) if es else repr(r[2][:300])))
            if os.environ.get("RAW"):
                print(repr(r[1].get("content-type")), repr(r[2]))
        for p in full_diff(base_tables, runs["rails"][1], "before", "after"):
            print("   " + p[:1500])
        print("    redis", runs["rails"][2])
        continue
    probs = []
    served = []
    (la, ta, ra_), (lb, tb, rb_) = runs["rails"], runs["rust"]
    if len(la) != len(lb):
        probs.append(f"step count {len(la)} vs {len(lb)}")
    for i, ((step, ra), (_, rb)) in enumerate(zip(la, lb)):
        p, who = compare(ra, rb)
        served.append(f"{ra[0]}{who}")
        probs += [f"[step {i + 1}] {x}" for x in p]
    probs += full_diff(ta, tb)
    if ra_ != rb_:
        probs.append(f"redis {ra_} vs {rb_}")
    if os.environ.get("SHOW_WRITES"):
        for p in full_diff(base_tables, ta, "before", "after"):
            print("   W " + p[:800])
    print(("SAME " if not probs else "DIFF ") + name + "  " + " ".join(served), flush=True)
    for p in probs:
        print("   " + p[:2500], flush=True)
    ok += not probs
if RUST != "-":
    print(f"{ok} of {len(flows)} identical")
    sys.exit(0 if ok == len(flows) else 1)
