#!/usr/bin/env python3
"""Gate 1: grade_change override events with a custom grading standard."""
import json, sys, urllib.error, urllib.request
rails, rust, setup = sys.argv[1:4]
s = json.load(open(setup))
def get(base, path, who):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json", "X-Canvas-Test-Reset": "1"}
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(s[f"{who}_p"])
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h), timeout=20)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers.get("link"), r.read().decode()
c = s["course"]
cases = [
    ("teacher override current_grade", f"/api/v1/audit/grade_change/courses/{c}/assignments/override?include[]=current_grade", "teacher"),
    ("teacher course current_grade", f"/api/v1/audit/grade_change/courses/{c}?include[]=current_grade", "teacher"),
    ("teacher course", f"/api/v1/audit/grade_change/courses/{c}", "teacher"),
    ("student refused", f"/api/v1/audit/grade_change/courses/{c}?include[]=current_grade", "student"),
]
same = 0
for label, path, who in cases:
    a, b = get(rails, path, who), get(rust, path, who)
    ok = a[0] == b[0] and a[1] == b[1] and json.loads(a[2]) == json.loads(b[2])
    same += ok
    print(("SAME " if ok else "DIFF ") + f"{label}: {a[0]} {a[2][:200]}" + ("" if ok else f"\n  rust {b[0]} {b[2][:400]}"))
print(f"{same}/{len(cases)} identical")
