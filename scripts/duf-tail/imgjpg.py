#!/usr/bin/env python3
"""Gate 1: GET /image.jpg, a path no route matches (rce_next_spec's <img src="image.jpg">)."""
import json, re, sys, urllib.request, urllib.error
rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin)
def get(base, pid, accept):
    h = {"Host": "www.example.com", "Accept": accept}
    if pid: h["X-Canvas-Test-Pseudonym"] = str(pid)
    try: r = urllib.request.urlopen(urllib.request.Request(base + "/image.jpg", headers=h), timeout=60)
    except urllib.error.HTTPError as e: r = e
    return r.status, r.headers.get("Content-Type"), r.read().decode("utf-8", "replace")
def norm(b):
    b = re.sub(r'(nonce|csrf|authenticity_token|_csrf_token)[^"\']*["\'][^"\']*["\']', r'\1=X', b)
    b = re.sub(r'"(id|current_user_id|USER_ID)":"?\d+"?', r'"\1":0', b)
    b = re.sub(r'\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d[^"]*', 'T', b)
    b = re.sub(r'>\s+<', '><', b)
    # Rust's layout never ends with a newline (pre-existing, every page)
    return b.rstrip()
IMG = "image/avif,image/webp,image/apng,image/svg+xml,image/*,*/*;q=0.8"
cases = [("logged out, image accept", None, IMG), ("logged in teacher, image accept", s["p"], IMG),
         ("logged out, html", None, "text/html"), ("logged in, html", s["p"], "text/html")]
ok = 0
for name, pid, acc in cases:
    a, b = get(rails, pid, acc), get(rust, pid, acc)
    same = a[0] == b[0] and a[1] == b[1] and norm(a[2]) == norm(b[2])
    ok += same
    print("SAME" if same else "DIFF", name, a[0], b[0], a[1], b[1])
    if not same:
        x, y = norm(a[2]), norm(b[2])
        i = next((i for i in range(min(len(x), len(y))) if x[i] != y[i]), min(len(x), len(y)))
        print("   at", i, x[max(0, i - 200):i + 200], "\n   vs", y[max(0, i - 200):i + 200])
print(f"{ok}/{len(cases)} identical")
print("IDS a 0"); print("IDS b 0")
