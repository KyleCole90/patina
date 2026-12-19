#!/usr/bin/env python3
"""w32 REST diff: rest.py CASES.py [filter]

GETs each case's path as its pseudonym from Rails and from Rust on slot
$SLOT (same restored DB) and compares status and body. CASES.py defines
CASES = [(label, path, pid)] and may use S (gx_$SLOT.json in W30_DIR).
"""
import json, os, sys, urllib.error, urllib.request


D = os.environ.get("W30_DIR")
SLOT = os.environ.get("SLOT", "6")
S = json.load(open(os.path.join(D, f"gx_{SLOT}.json")))


def ip(n):
    import subprocess
    r = subprocess.run(["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}} {{end}}", n],
                       capture_output=True, text=True)
    return r.stdout.split()[0]


def get(base, path, pid):
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Forgery": "0",
         "X-Canvas-Test-Now": "2026-12-12T12:00:00Z", "X-Canvas-Test-Time-Frozen": "1",
         "X-Canvas-Test-Pseudonym": str(pid)}
    try:
        with urllib.request.urlopen(urllib.request.Request(f"http://{base}:3000{path}", headers=h), timeout=120) as r:
            return r.status, r.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode()


def norm(b):
    b = b.removeprefix("while(1);")
    try:
        v = json.loads(b)
    except Exception:
        return b
    if isinstance(v, dict) and "error_report_id" in v:
        v["error_report_id"] = "<id>"
    return json.dumps(v)


ns = {"S": S}
exec(open(sys.argv[1]).read(), ns)
flt = sys.argv[2] if len(sys.argv) > 2 else ""
rails, rust = ip(f"canvas-test-server-{SLOT}"), ip(f"canvas-rust-test-server-{SLOT}")
ok = bad = 0
for label, path, pid in ns["CASES"]:
    if flt not in label:
        continue
    a, b = get(rails, path, pid), get(rust, path, pid)
    if a[0] == b[0] and norm(a[1]) == norm(b[1]):
        ok += 1
        print(f"OK   {label} {a[0]} {norm(a[1])[:300]}")
    else:
        bad += 1
        print(f"DIFF {label}: {a[0]} vs {b[0]}\n  rails {norm(a[1])[:1500]}\n  rust  {norm(b[1])[:1500]}\n")
print(f"SUMMARY: {ok}/{ok + bad} identical")
