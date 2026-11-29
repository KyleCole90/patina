"""Gate 1 helper: send each (who, method, path) case to Rails and Rust on the same
DB state; compare status, Location, WWW-Authenticate, Cache-Control and body.
Usage: get_diff.py RAILS RUST SETUP_JSON CASES_PY   (CASES_PY defines cases(s) -> list)"""
import json, re, sys, urllib.error, urllib.request, runpy
rails, rust, s = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
cases = runpy.run_path(sys.argv[4])["cases"](s)
class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k): return None
op = urllib.request.build_opener(NoRedirect)
def send(base, who, method, path, accept):
    h = {"Host": "www.example.com", "Accept": accept, "X-Canvas-Test-Reset": "1"}
    if s.get("root"): h["X-Canvas-Test-Domain-Root-Account"] = str(s["root"])
    if who: h["X-Canvas-Test-Pseudonym"] = str(s[who])
    req = urllib.request.Request(base + path, headers=h, method=method, data=b"" if method != "GET" else None)
    try: r = op.open(req, timeout=60)
    except urllib.error.HTTPError as e: r = e
    b = r.read().decode("utf-8", "replace")
    hd = {k: r.headers.get(k) for k in ("Location", "WWW-Authenticate", "Cache-Control", "Link")}
    try: b = json.loads(b[9:] if b.startswith("while(1);") else b)
    except ValueError: pass
    return r.status, hd, b
same = 0
for c in cases:
    who, method, path = c[:3]
    accept = c[3] if len(c) > 3 else "application/json"
    x, y = send(rails, who, method, path, accept), send(rust, who, method, path, accept)
    ok = x == y; same += ok
    print("SAME" if ok else "DIFF", x[0], y[0], who, method, path)
    if not ok:
        for i, n in ((1, "headers"), (2, "body")):
            if x[i] != y[i]: print(f"  {n} rails {json.dumps(x[i])[:700]}\n  {n} rust  {json.dumps(y[i])[:700]}")
print(f"{same} of {len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)
