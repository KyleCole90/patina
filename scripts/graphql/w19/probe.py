#!/usr/bin/env python3
"""probe.py CASES.py [filter] — run each case on Rails (slot 7) and, when the
Rust server is up, on Rust; print both. CASES.py defines CASES = [(label, rsfile, DOCCONST, vars, pid)]
and may use S (gx_7.json) and O (oc/seed.json)."""
import json, re, sys, subprocess, urllib.request, urllib.error, os
sys.path.insert(0, "/home/kyle/dev/canvas-lms/rust/scripts")
from served import rust_served
WT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../../crates/web/src/routes/graphql/")
D = "/scratch/wave19-leftovers/graphql-e/"
S = json.load(open(D + "gx_7.json"))
O = json.load(open(D + "oc/seed.json")) if os.path.exists(D + "oc/seed.json") else {}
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
    if op: body["operationName"] = op
    h = {"Host": "www.example.com", "Content-Type": "application/json", "Accept": "application/json", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "0"}
    if pid: h["X-Canvas-Test-Pseudonym"] = str(pid)
    req = urllib.request.Request(f"http://{base}:3000/api/graphql", data=json.dumps(body).encode(), method="POST", headers=h)
    try:
        with urllib.request.urlopen(req, timeout=120) as r: return r.status, r.read().decode(), r.headers
    except urllib.error.HTTPError as e: return e.code, e.read().decode(), e.headers
def norm(b):
    try: v = json.loads(b)
    except Exception: return b
    if isinstance(v, dict) and "error_report_id" in v: v["error_report_id"] = "<id>"
    return json.dumps(v)
ns = {"S": S, "O": O, "json": json}
exec(open(sys.argv[1]).read(), ns)
flt = sys.argv[2] if len(sys.argv) > 2 else ""
rails = ip("canvas-test-server-7"); rust = None if os.environ.get("RAILS_ONLY") else ip("canvas-rust-test-server-7")
ok = bad = served = 0
for c in ns["CASES"]:
    label, f, name, v, pid = c[:5]
    if flt not in label: continue
    d = doc(f, name) if f else name
    rs, rb, _ = send(rails, pid, d, v)
    if not rust:
        print(f"RAILS {label}: {rs} {norm(rb)[:int(os.environ.get("W","500"))]}"); continue
    us, ub, uh = send(rust, pid, d, v)
    by = rust_served(uh); served += bool(by)
    if rs != us or norm(rb) != norm(ub):
        bad += 1; print(f"DIFF {label} ({'rust' if by else 'rails'}): {rs} vs {us}\n  rails {norm(rb)[:int(os.environ.get("W","500"))]}\n  rust  {norm(ub)[:500]}")
    else:
        ok += 1; print(f"OK   {label} ({'rust' if by else 'rails'}) {rs} {norm(rb)[:160]}")
if rust: print(f"SUMMARY: {ok}/{ok+bad} identical, {served} served by Rust")
