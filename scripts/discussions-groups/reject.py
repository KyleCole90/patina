#!/usr/bin/env python3
"""Gate 1: REST enrollment reject with assignments (SLM recompute) and refusals."""
import json, sys, urllib.request, urllib.error
rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin)
def req(base, side, tok, eid):
    d = s["sides"][side]
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Now": s["now"],
         "X-Canvas-Test-Time-Frozen": "1", "Authorization": "Bearer " + d[tok]}
    r = urllib.request.Request(f"{base}/api/v1/courses/{d['course']}/enrollments/{d[eid]}/reject", data=b"", headers=h, method="POST")
    try: resp = urllib.request.urlopen(r, timeout=60)
    except urllib.error.HTTPError as e: resp = e
    return resp.status, resp.read().decode()
cases = [("teacher may not reject", "ttok", "e"), ("student rejects", "tok", "e"), ("again", "tok", "e"),
         ("grouped student rejects (fallback)", "tok2", "e2")]
ok = 0
for name, tok, eid in cases:
    a, b = req(rails, "a", tok, eid), req(rust, "b", tok, eid)
    same = a == b
    ok += same
    print("SAME" if same else "DIFF", name, a[0], b[0], "" if same else f"{a[1][:300]} vs {b[1][:300]}")
print(f"{ok}/{len(cases)} identical")
for side in "ab": print("IDS", side, s["sides"][side]["course"])
