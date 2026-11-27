#!/usr/bin/env python3
"""Gate 1: GET /api/v1/groups/:id/activity_stream with stream items (same fixtures for both servers)."""
import json, sys, urllib.error, urllib.request
rails, rust, setup, slot = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4]
s = json.load(open(setup))
HDRS = ["content-type", "link", "cache-control"]

def get(base, path, who):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "Accept": "application/json"}
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(s[who])
    try:
        x = urllib.request.urlopen(urllib.request.Request(base + path, headers=h), timeout=30)
    except urllib.error.HTTPError as e:
        x = e
    return x.status if hasattr(x, "status") else x.code, {k: x.headers.get(k) for k in HDRS}, x.read().decode()

g = s["group"]
CASES = [(f"/api/v1/groups/{g}/activity_stream", "student"), (f"/api/v1/groups/{g}/activity_stream?per_page=1", "student"),
         (f"/api/v1/groups/{g}/activity_stream", "teacher"), (f"/api/v1/groups/{g}/activity_stream", "other"),
         (f"/api/v1/groups/{g}/activity_stream", None)]
ok = 0
for path, who in CASES:
    a, b = get(rails, path, who), get(rust, path, who)
    same = a == b
    ok += same
    print(("SAME " if same else "DIFF ") + f"GET {path} as {who} -> {a[0]}/{b[0]} ({len(json.loads(a[2])) if a[0] == 200 else '-'} items)")
    if not same:
        print("  rails:", a[1], a[2][:1200]); print("  rust: ", b[1], b[2][:1200])
print(f"{ok}/{len(CASES)} identical")
sys.exit(0 if ok == len(CASES) else 1)
