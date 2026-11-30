#!/usr/bin/env python3
"""file_session/clear parity: status, headers, body and which cookies are set."""
import json, sys, urllib.request, urllib.error
rails, rust, setup = sys.argv[1:4]
s = json.load(open(setup))
HEADERS = ["content-type", "cache-control", "pragma", "x-canvas-user-id", "x-frame-options", "content-security-policy",
           "x-content-type-options", "referrer-policy"]
def get(base, who, accept, xhr):
    h = {"Host": "127.0.0.1:3000", "Accept": accept, "X-Canvas-Test-Reset": "1"}
    if who: h["X-Canvas-Test-Pseudonym"] = str(s[f"{who}_p"])
    if xhr: h["X-Requested-With"] = "XMLHttpRequest"
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + "/file_session/clear", headers=h), timeout=30)
        return r.status, r.headers, r.read()
    except urllib.error.HTTPError as e:
        return e.code, e.headers, e.read()
ok = 0
cases = [("anon image", None, "image/avif,image/webp,*/*", False), ("logged in image", "user", "image/avif,image/webp,*/*", False),
         ("logged in html", "user", "text/html", False), ("logged in xhr", "user", "*/*", True)]
for label, who, accept, xhr in cases:
    a, b = get(rails, who, accept, xhr), get(rust, who, accept, xhr)
    probs = []
    if a[0] != b[0]: probs.append(f"status {a[0]} {b[0]}")
    for k in HEADERS:
        if a[1].get(k) != b[1].get(k): probs.append(f"{k}: rails={a[1].get(k)!r} rust={b[1].get(k)!r}")
    ca = sorted(c.split("=")[0] for c in a[1].get_all("set-cookie") or [])
    cb = sorted(c.split("=")[0] for c in b[1].get_all("set-cookie") or [])
    if ca != cb: probs.append(f"cookies rails={ca} rust={cb}")
    if a[2] != b[2]: probs.append(f"body rails={a[2][:80]!r} rust={b[2][:80]!r}")
    if probs: print(f"FAIL {label}:"); [print("  ", p) for p in probs]
    else: ok += 1; print(f"PASS {label} -> {b[0]} cookies={cb}")
print(f"\nResult: {ok}/{len(cases)} identical")
sys.exit(0 if ok == len(cases) else 1)
