#!/usr/bin/env python3
"""Gate 1 driver. Usage: diff.py CASESET RAILS_URL RUST_URL SEED_CMD DB RAILS_CONTAINER
Each case set in cases.py is a function (seed) -> list of Case. Read cases run
on one seed: Rails twice (to find fields that differ between Rails runs) and
Rust once. A write case reseeds before each side and compares the rows its
`rows` SQL selects."""
import json, re, subprocess, sys, time, urllib.error, urllib.request
sys.path.insert(0, __file__.rsplit("/", 1)[0])
import cases as C

SEED_DAY = time.strftime('%Y-%m-%d', time.gmtime())
caseset, RAILS, RUST, SEED_CMD, DB, RAILS_C = sys.argv[1:7]
HEADERS = ["content-type", "location", "cache-control", "link", "pragma"]

def seed():
    out = subprocess.check_output(SEED_CMD, shell=True, text=True, stderr=subprocess.DEVNULL)
    s = json.loads([l for l in out.splitlines() if l.startswith("{")][-1])
    # the seed wipes the DB; Rails caches the default developer key and accounts
    subprocess.run(["docker", "restart", RAILS_C], stdout=subprocess.DEVNULL, check=True)
    for _ in range(100):
        try: urllib.request.urlopen(RAILS + "/health_check", timeout=5); break
        except Exception: time.sleep(2)
    return s

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k): return None
opener = urllib.request.build_opener(NoRedirect)

def send(base, s, c):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Now": "2026-05-04T12:00:00.000000Z",
         "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Domain-Root-Account": str(s["root"]), "Accept": "text/html"}
    if c.who: h["X-Canvas-Test-Pseudonym"] = str(s[c.who + "_p"])
    h.update(c.headers)
    data = None
    if c.form is not None:
        data = urllib.parse.urlencode(c.form, doseq=True).encode()
        h["Content-Type"] = "application/x-www-form-urlencoded"
    try: r = opener.open(urllib.request.Request(base + c.path, data=data, headers=h, method=c.method), timeout=120)
    except urllib.error.HTTPError as e: r = e
    return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read().decode("utf-8", "replace")

def norm(b):
    b = re.sub(r'(csrf|nonce|request_id|session_id|authenticity_token|page_view_id)(\\?"?\s*[:=]?\s*\\?"?)[A-Za-z0-9._~+/=%-]{5,}', r'\1 U', b)
    b = re.sub(r'content="[A-Za-z0-9+/=%_-]{40,}"', 'content="TOKEN"', b)
    # the seed runs on the real clock and is redone before each side of a write
    b = re.sub(SEED_DAY + r'[T ][0-9:.]+Z?', 'SEEDTIME', b)
    b = re.sub(r'Unexpected error, ID: \d+', 'Unexpected error, ID: N', b)
    return re.sub(r'\s+', ' ', b).strip()

def rows(sql):
    if not sql: return ""
    return norm(subprocess.check_output(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", DB, "-At", "-c", sql], text=True))

def compare(name, a, b, a2=None):
    probs = []
    if a[0] != b[0]: probs.append(f"status {a[0]} vs {b[0]}")
    probs += [f"{h}: {a[1].get(h)!r} vs {b[1].get(h)!r}" for h in HEADERS if a[1].get(h) != b[1].get(h)]
    x, y = norm(a[2]), norm(b[2])
    if x != y:
        i = next((i for i in range(min(len(x), len(y))) if x[i] != y[i]), min(len(x), len(y)))
        probs.append(f"body\n   R: {x[max(0, i - 200):i + 300]}\n   S: {y[max(0, i - 200):i + 300]}")
    selfdiff = "" if a2 is None or (a2[0], norm(a2[2]), a2[1].get("location")) == (a[0], x, a[1].get("location")) else " (rails differs from itself)"
    print(("SAME " if not probs else "DIFF ") + name + f" [{a[0]} {a[1].get('location', '')}]" + selfdiff)
    for p in probs: print("   " + p)
    return not probs

ok = total = 0
s = seed()
for c in C.SETS[caseset](s):
    total += 1
    if c.write:
        s = seed(); ra = send(RAILS, s, c); da = rows(c.rows(s) if callable(c.rows) else c.rows)
        s = seed(); rb = send(RUST, s, c); db = rows(c.rows(s) if callable(c.rows) else c.rows)
        same = compare(c.name, ra, rb)
        if da != db:
            print(f"   rows differ\n   R: {da[:600]}\n   S: {db[:600]}"); same = False
        ok += same
        s = seed()
    else:
        ra, ra2, rb = send(RAILS, s, c), send(RAILS, s, c), send(RUST, s, c)
        ok += compare(c.name, ra, rb, ra2)
print(f"{ok} of {total} identical")
