#!/usr/bin/env python3
"""Gate 1: the router 404 page for a logged-out request (ExceptionsApp), Rails twice vs Rust.
Usage: nf404.py SLOT"""
import re, subprocess, sys, urllib.error, urllib.request
SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 8
ip = lambda n: subprocess.check_output(["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", n], text=True).strip()
RAILS, RUST = f"http://{ip(f'canvas-test-server-{SLOT}')}:3000", f"http://{ip(f'canvas-rust-test-server-{SLOT}')}:3000"
def get(base, path, accept, pid=None):
    method = "GET"
    if path.startswith("POST "): method, path = "POST", path[5:]
    h = {"Host": "www.example.com", "Accept": accept}
    if pid: h["X-Canvas-Test-Pseudonym"] = pid
    try: r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h, method=method, data=b"" if method == "POST" else None), timeout=60)
    except urllib.error.HTTPError as e: r = e
    cookies = sorted(c.split("=", 1)[0] for c in (r.headers.get_all("Set-Cookie") or []))
    return r.status, r.headers.get("Content-Type"), cookies, r.read().decode("utf-8", "replace")
def n(s):
    s = re.sub(r'(csrf|nonce|request_id|session_id|authenticity_token)(\\?"?\s*[:=]?\s*\\?"?|\s*X?)[A-Za-z0-9._~+/=%-]{5,}', r'\1 U', s)
    s = re.sub(r'content="[A-Za-z0-9+/=%_-]{40,}"', 'content="TOKEN"', s)
    s = re.sub(r'>\s+<', '><', s)
    # Rust's layout never ends with a newline (pre-existing, every page)
    return s.rstrip()
cases = [("/api/lti/assignments/1/submissions/2originality_report/48", "application/json"),
         ("POST /api/lti/assignments/1/files/2/originality_report", "application/json"),
         ("/no_such_page_w16", "text/html"), ("/no_such_page_w16", "*/*")]
# a logged-in user, any login in the slot's DB
PID = subprocess.check_output(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", f"canvas_test_{SLOT}", "-At", "-c",
                               "SELECT min(id) FROM pseudonyms WHERE workflow_state = 'active'"], text=True).strip()
cases += [(p, a, PID) for p, a in [("/api/lti/assignments/1/submissions/2originality_report/48", "application/json"), ("/no_such_page_w16", "text/html")]]
ok = 0
for path, acc, *pid in cases:
    pid = pid[0] if pid else None
    a1, a2, b = get(RAILS, path, acc, pid), get(RAILS, path, acc, pid), get(RUST, path, acc, pid)
    x1, x2, y = (a1[:3], n(a1[3])), (a2[:3], n(a2[3])), (b[:3], n(b[3]))
    same = x1 == y; ok += same
    print("SAME" if same else "DIFF", path, acc, "logged in" if pid else "logged out", a1[0], b[0], "(rails self:", "same)" if x1 == x2 else "differs)")
    if not same:
        print("   ", x1[0], y[0])
        i = next((i for i in range(min(len(x1[1]), len(y[1]))) if x1[1][i] != y[1][i]), min(len(x1[1]), len(y[1])))
        print("   R:", x1[1][max(0, i - 200):i + 300]); print("   S:", y[1][max(0, i - 200):i + 300])
print(f"{ok}/{len(cases)} identical")
