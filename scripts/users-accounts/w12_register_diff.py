#!/usr/bin/env python3
"""Wave 12 Gate 1: GET /register and /register_from_website redirects (users#new), Rails vs Rust."""
import json, sys, urllib.error, urllib.request

rails, rust = sys.argv[1].rstrip("/"), sys.argv[2].rstrip("/")
S = json.load(sys.stdin if sys.argv[3] == "-" else open(sys.argv[3]))

def get(base, path, who):
    h = {"Host": "127.0.0.1:3000", "Accept": "text/html", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "0"}
    if who: h["X-Canvas-Test-Pseudonym"] = str(S["pseudonyms"][who])
    class NoRedirect(urllib.request.HTTPRedirectHandler):
        def redirect_request(self, *a, **k): return None
    try: r = urllib.request.build_opener(NoRedirect).open(urllib.request.Request(base + path, headers=h), timeout=60)
    except urllib.error.HTTPError as e: r = e
    body = r.read().decode()
    return r.status, r.headers.get("location"), body if r.status in (301, 302) else len(body) > 0

same = 0
CASES = [(None, "/register"), (None, "/register_from_website"), ("admin", "/register")]
for who, path in CASES:
    a, b = get(rails, path, who), get(rust, path, who)
    ok = a == b; same += ok
    print(("SAME " if ok else "DIFF ") + f"{S.get('label')} {who} {path}: {a[0]}/{b[0]} {a[1]}" + ("" if ok else f"\n  rails={a}\n  rust ={b}"))
print(f"{same}/{len(CASES)} identical")
