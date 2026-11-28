#!/usr/bin/env python3
"""Gate 1: files api_show for students in limited-access accounts."""
import json, re, sys, urllib.error, urllib.request
rails, rust, setup = sys.argv[1:4]
s = json.load(open(setup))
def get(base, path, who, referer):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Pseudonym": str(s[f"{who}_p"])}
    if referer:
        h["Referer"] = "http://127.0.0.1:3000/courses"
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h), timeout=30)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, re.sub(r'"(uuid|updated_at|created_at|modified_at)":"[^"]*"|verifier=[A-Za-z0-9]+', "", r.read().decode())
a_ = s["att"]
cases = [("student no referer refused", f"/api/v1/files/{a_}", "student", False),
         ("student with referer", f"/api/v1/files/{a_}", "student", True),
         ("teacher no referer", f"/api/v1/files/{a_}", "teacher", False),
         ("student missing file no referer", "/api/v1/files/999999999", "student", False)]
same = 0
for label, path, who, ref in cases:
    a, b = get(rails, path, who, ref), get(rust, path, who, ref)
    ok = a == b
    same += ok
    print(("SAME " if ok else "DIFF ") + f"{label}: {a[0]} {a[1][:150]}" + ("" if ok else f"\n  rust {b[0]} {b[1][:300]}"))
print(f"{same}/{len(cases)} identical")
