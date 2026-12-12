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
import gate_db
from served import served_by

RAILS, RUST, SEED_CMD, DB = sys.argv[1:5]
NOW = os.environ.get("TEST_NOW", "2026-12-05T12:00:00.000000Z")
HEADERS = ["content-type", "etag", "cache-control", "pragma", "allow", "content-length"]


def seed():
    seeded = subprocess.run(SEED_CMD, shell=True, text=True, capture_output=True)
    if seeded.returncode:
        sys.stderr.write(seeded.stderr)
        seeded.check_returncode()
    out = seeded.stdout
    return json.loads([l for l in out.splitlines() if l.startswith("{")][-1])


def redis_db():
    return str(int(re.search(r'(\d+)$', DB).group(1)) + 1)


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


MASK = {"uuid", "request_context_id", "backtrace"}


def masked(cols, lines):
    names = [c.strip().strip('"') for c in cols.split(",")]
    idx = [i for i, n in enumerate(names) if n in MASK]
    out = []
    for l in lines:
        f = l.split("\t")
        for i in idx:
            if i < len(f):
                f[i] = "M"
        # New salts are random. Keep the cost and algorithm visible, so
        # an unchanged legacy hash or a different upgrade still fails.
        if "crypted_password" in names and "password_salt" in names:
            i = names.index("crypted_password")
            if re.fullmatch(r"\d+\$\d+\$\d+\$[a-f0-9]{64}\$[a-f0-9]{64}", f[i]):
                f[i] = f[i].rsplit("$", 2)[0] + "$salt$hash"
                f[names.index("password_salt")] = "M"
                for col, pattern in (("persistence_token", r"[a-f0-9]{128}"), ("perishable_token", r"[a-zA-Z0-9_-]{20}")):
                    j = names.index(col)
                    if re.fullmatch(pattern, f[j]):
                        f[j] = "M"
        if "request_context_id" in names and "data" in names:
            i = names.index("data")
            # The Ruby process hashes Mime::Type with a random seed. The
            # containers also have distinct hostnames and process IDs.
            f[i] = re.sub(r"  hash: -?\d+", "  hash: H", f[i])
            f[i] = re.sub(r"hostname: '?[0-9a-f]+'?", "hostname: M", f[i])
            f[i] = re.sub(r"pid: \d+", "pid: P", f[i])
            # SOAPException embeds the Ruby backtrace in the fault text.
            # The frame count changes where the 1024-char truncation falls.
            for col in ("message", "data"):
                j = names.index(col)
                f[j] = re.sub(r'(<backtrace n1:arrayType="xsd:anyType)\[\d+\].*?\.\.\.<truncated>',
                              r'\1[frames]...<truncated>', f[j])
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
            at = lambda a, b: max(0, next((i for i, (x, y) in enumerate(zip(a, b)) if x != y), min(len(a), len(b))) - 80)
            cs = [f"{n}: {a[at(a, b):][:300]!r} vs {b[at(a, b):][:300]!r}" for n, a, b in zip(names, fa, fb) if a != b]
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
        if h == "content-length" and a[0] >= 500 and b[0] >= 500:
            # The two HTML layouts indent differently. Validate each
            # declared length against the actual body before comparing DOM text.
            for status, headers, body in (a, b):
                if headers.get(h) != str(len(body.encode())):
                    probs.append(f"incorrect {h} for {status}")
            continue
        if a[1].get(h) != b[1].get(h):
            probs.append(f"{h}: {a[1].get(h)!r} vs {b[1].get(h)!r}")
    x, y = a[2], b[2]
    if a[0] >= 500 and b[0] >= 500:
        # error pages carry request ids; compare their text only
        x = re.sub(r'[0-9a-f-]{36}|\d{5,}', 'N', re.sub(r'\s+', ' ', x)).strip()
        y = re.sub(r'[0-9a-f-]{36}|\d{5,}', 'N', re.sub(r'\s+', ' ', y)).strip()
    if x != y:
        i = next((i for i in range(min(len(x), len(y))) if x[i] != y[i]), min(len(x), len(y)))
        probs.append(f"body\n      R: {x[max(0, i - 200):i + 300]!r}\n      S: {y[max(0, i - 200):i + 300]!r}")
    server = served_by(b[1])
    if os.environ.get("REQUIRE_RUST") and server != "rust":
        probs.append(f"served by {server}")
    who = f" ({server})"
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
snap = gate_db.snapshot(DB)
base_tables = gate_db.tables(snap)
ok = 0
for name, flow in flows:
    runs = {}
    sides = (("rails", RAILS),) if RUST == "-" else (("rails", RAILS), ("rust", RUST))
    for side, base in sides:
        gate_db.restore(DB, snap, redis_db())
        # Folder.assert_path and the special accounts may have been cached
        # during a previous flow, before these rows were restored.
        urllib.request.urlopen(urllib.request.Request(
            RAILS + "/health_check", headers={"X-Canvas-Test-Reset": "1"}), timeout=120).close()
        sd = Side(base, s)
        flow(sd)
        runs[side] = (sd.log, gate_db.tables(gate_db.snapshot(DB)), redis_dump())
        if os.environ.get("DUMP"):
            safe = name.replace("/", "_")
            with open(f"{os.environ['DUMP']}.{safe}.{side}", "w") as f:
                json.dump([sd.log, runs[side][1].get("error_reports")], f)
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
