#!/usr/bin/env python3
"""Wave 12 Gate 1: POST _method=put to /api/v1/users/:id and /settings, Rails vs Rust, same DB state.
Both sides write the same values, so the second write is a no-op apart from updated_at."""
import json, sys, urllib.error, urllib.parse, urllib.request

rails, rust = sys.argv[1].rstrip("/"), sys.argv[2].rstrip("/")
S = json.load(sys.stdin if sys.argv[3] == "-" else open(sys.argv[3]))
P, ME = S["pseudonyms"], S["me"]

def post(base, path, who, form, header=None):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json, text/javascript, */*; q=0.01", "X-Requested-With": "XMLHttpRequest",
         "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "0", "Content-Type": "application/x-www-form-urlencoded"}
    if header: h["X-HTTP-Method-Override"] = header
    if who: h["X-Canvas-Test-Pseudonym"] = str(P[who])
    try: r = urllib.request.urlopen(urllib.request.Request(base + path, data=urllib.parse.urlencode(form).encode(), headers=h, method="POST"), timeout=60)
    except urllib.error.HTTPError as e: r = e
    body = r.read().decode()
    try:
        body = json.loads(body)
        if isinstance(body, dict):
            body = {k: ("T" if k.endswith("_at") and v else v) for k, v in body.items()}
    except ValueError: pass
    return r.status, body

CASES = [("me", "/api/v1/users/self/settings", {"_method": "put", "manual_mark_as_read": "true"}, None),
         ("me", "/api/v1/users/self/settings", {"collapse_global_nav": "true"}, "PUT"),
         ("me", f"/api/v1/users/{ME}/settings", {"_method": "PUT", "hide_dashcard_color_overlays": "1"}, None),
         ("other", f"/api/v1/users/{ME}/settings", {"_method": "put", "manual_mark_as_read": "false"}, None),
         ("me", "/api/v1/users/self", {"_method": "put", "user[short_name]": "Selfie"}, None),
         ("other", f"/api/v1/users/{ME}", {"_method": "put", "user[short_name]": "Hacked"}, None),
         ("me", "/api/v1/users/self/settings", {"manual_mark_as_read": "true"}, None)]
same = 0
for who, path, form, hdr in CASES:
    a, b = post(rails, path, who, form, hdr), post(rust, path, who, form, hdr)
    ok = a == b; same += ok
    print(("SAME " if ok else "DIFF ") + f"{who} {path} {form}: {a[0]}/{b[0]}")
    if not ok: print(f"  rails={json.dumps(a)[:1500]}\n  rust ={json.dumps(b)[:1500]}")
print(f"{same}/{len(CASES)} identical")
