#!/usr/bin/env python3
"""Parity for assignment override uniqueness errors (no writes happen on 400).
Usage: http_diff.py RAILS RUST FIXTURES_JSON"""
import json, sys, urllib.error, urllib.parse, urllib.request
rails, rust, fx = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
def send(base, method, path, body):
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Pseudonym": str(fx["teacher"]), "Content-Type": "application/x-www-form-urlencoded"}
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, data=urllib.parse.urlencode(body, doseq=True).encode(), headers=h, method=method), timeout=60)
        return r.status, r.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode()
c, a = fx["course"], fx["asg"]
cases = [
    ("create duplicate section", "POST", f"/api/v1/courses/{c}/assignments/{a}/overrides",
     {"assignment_override[course_section_id]": fx["sec"], "assignment_override[due_at]": "2031-01-01T00:00:00Z"}),
    ("create duplicate student", "POST", f"/api/v1/courses/{c}/assignments/{a}/overrides",
     {"assignment_override[student_ids][]": fx["s1"], "assignment_override[title]": "dup"}),
    ("update duplicate student", "PUT", f"/api/v1/courses/{c}/assignments/{a}/overrides/{fx['other']}",
     {"assignment_override[student_ids][]": [fx["s1"], fx["s2"]]}),
]
ok = 0
for name, m, path, body in cases:
    x, y = send(rails, m, path, body), send(rust, m, path, body)
    if x == y:
        ok += 1
        print(f"ok   {name} ({x[0]})")
    else:
        print(f"DIFF {name}\n  rails {x}\n  rust  {y}")
print(f"{ok} of {len(cases)} identical")
sys.exit(0 if ok == len(cases) else 1)
