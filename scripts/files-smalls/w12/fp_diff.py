#!/usr/bin/env python3
"""Gate 1: file_previews#show fragments (no layout), raw body compare."""
import json, sys, urllib.error, urllib.request
rails, rust, setup = sys.argv[1:4]
s = json.load(open(setup))
class NR(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a):
        return None
op = urllib.request.build_opener(NR())
def get(base, path, who):
    h = {"Host": "127.0.0.1:3000", "Accept": "text/html", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Pseudonym": str(s[f"{who}_p"])}
    try:
        r = op.open(urllib.request.Request(base + path, headers=h), timeout=30)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers.get("content-type"), r.headers.get("location"), r.read().decode()
same = 0
for label, path, who in s["previews"]:
    a, b = get(rails, path, who), get(rust, path, who)
    ok = a == b
    same += ok
    print(("SAME " if ok else "DIFF ") + f"{label}: {a[0]} {a[2]} {a[3][:200]!r}" + ("" if ok else f"\n  rust {b[0]} {b[1]} {b[2]} {b[3][:400]!r}\n  rails ct {a[1]}"))
print(f"{same}/{len(s['previews'])} identical")
