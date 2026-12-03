"""Shared gate-1 helpers: send one case to both servers, normalize, diff."""
import os, re, sys, urllib.request, urllib.error, urllib.parse
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
from served import rust_served

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k): return None
opener = urllib.request.build_opener(NoRedirect)

def flash_of(base, resp, pid):
    """Follow a redirect with the response's cookies; the flash messages the page shows."""
    cookies = [c.split(";")[0] for c in resp[4].get_all("Set-Cookie") or []]
    loc = resp[2].replace("http://www.example.com", "")
    r = send(base, "GET", loc, pid, headers={"Cookie": "; ".join(cookies)} if cookies else None)
    return re.findall(r'"notices":\[[^\]]*\]', r[3])

def send(base, method, path, pid=None, accept="text/html", body=None, headers=None):
    h = {"Host": "www.example.com", "Accept": accept}
    if pid: h["X-Canvas-Test-Pseudonym"] = str(pid)
    h.update(headers or {})
    data = None
    if body is not None:
        data = urllib.parse.urlencode(body).encode()
        h["Content-Type"] = "application/x-www-form-urlencoded"
    try: r = opener.open(urllib.request.Request(base + path, data=data, headers=h, method=method), timeout=120)
    except urllib.error.HTTPError as e: r = e
    return r.status, r.headers.get("Content-Type"), r.headers.get("Location"), r.read().decode("utf-8", "replace"), r.headers

def norm(b, rails, rust):
    b = b.replace(rails, "BASE").replace(rust, "BASE")
    b = re.sub(r'(nonce|csrf|authenticity_token|_csrf_token)[^"\']*["\'][^"\']*["\']', r'\1=X', b)
    b = re.sub(r'\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d[^"]*', 'T', b)
    b = re.sub(r'"(request_id|REQUEST_ID|session_id)":"[^"]*"', r'"\1":"X"', b)
    b = re.sub(r'>\s+<', '><', b)
    return b.strip()

def run(rails, rust, cases, verbose=False):
    ok = 0
    for c in cases:
        name, method, path, pid = c[:4]
        kw = c[4] if len(c) > 4 else {}
        a, b = send(rails, method, path, pid, **kw), send(rust, method, path, pid, **kw)
        la = (a[2] or "").replace(rails, "BASE"); lb = (b[2] or "").replace(rust, "BASE")
        same = a[0] == b[0] and a[1] == b[1] and la == lb and norm(a[3], rails, rust) == norm(b[3], rails, rust)
        if same and a[0] == 302 and la.startswith("BASE"):
            fa, fb = flash_of(rails, a, pid), flash_of(rust, b, pid)
            if fa != fb:
                same = False
                print("   flash", fa, "\n   vs", fb)
        ok += same
        who = "rust" if rust_served(b[4]) else "PROXY"
        print("SAME" if same else "DIFF", who, name, a[0], b[0], a[1], b[1], la, lb)
        if not same:
            x, y = norm(a[3], rails, rust), norm(b[3], rails, rust)
            i = next((i for i in range(min(len(x), len(y))) if x[i] != y[i]), min(len(x), len(y)))
            print("   at", i, x[max(0, i - 300):i + 300], "\n   vs", y[max(0, i - 300):i + 300])
    print(f"{ok}/{len(cases)} identical")
