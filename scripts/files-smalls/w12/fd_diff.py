#!/usr/bin/env python3
"""Gate 1: DELETE /api/v1/files/:id?replace=1, Rails on one copy, Rust on its twin."""
import json, re, sys, urllib.error, urllib.request
rails, rust, setup = sys.argv[1:4]
s = json.load(open(setup))
def delete(base, fid, who):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json", "X-Canvas-Test-Pseudonym": str(s[f"{who}_p"])}
    r = urllib.request.Request(f"{base}/api/v1/files/{fid}?replace=1", headers=h, method="DELETE")
    try:
        r = urllib.request.urlopen(r, timeout=30)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode()
def norm(t, fid):
    t = t.replace(str(fid), "<id>")
    t = re.sub(r'"(uuid|updated_at|modified_at|created_at)":"[^"]*"', r'"\1":"<x>"', t)
    t = re.sub(r"verifier=[A-Za-z0-9]+", "verifier=<v>", t)
    return t
cases = [("user self", "user_self", "owner"), ("admin on user file", "user_admin", "admin"),
         ("assignment file", "assignment", "admin"), ("quiz submission file", "quiz_sub", "admin"),
         ("teacher refused (no become_user)", "refused", "teacher")]
same = 0
for label, k, who in cases:
    a_id, b_id = s["pairs"][k]
    a, b = delete(rails, a_id, who), delete(rust, b_id, who)
    ok = a[0] == b[0] and norm(a[1], a_id) == norm(b[1], b_id)
    same += ok
    print(("SAME " if ok else "DIFF ") + f"{label}: {a[0]} {a[1][:150]}" + ("" if ok else f"\n  rust {b[0]} {b[1][:400]}\n  rails {a[1][:400]}"))
print(f"{same}/{len(cases)} identical")
