#!/usr/bin/env python3
"""Gate 1: section and enrollment APIs on a deleted course with a bearer token."""
import json, sys, urllib.error, urllib.request

rails, rust, s = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))


def send(base, method, path, who):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "Accept": "application/json",
         "Authorization": "Bearer " + s["tokens"][who]}
    data = b"{}" if method == "POST" else None
    if data:
        h["Content-Type"] = "application/json"
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, data=data, headers=h, method=method))
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read()


c, sec = s["course_id"], s["section_id"]
cases = []
for who in ("admin", "teacher"):
    cases += [("GET", f"/api/v1/courses/{c}/sections", who), ("POST", f"/api/v1/courses/{c}/sections", who),
              ("GET", f"/api/v1/courses/{c}/sections/{sec}", who), ("GET", f"/api/v1/courses/{c}/enrollments", who)]
same = 0
for m, p, who in cases:
    a, b = send(rails, m, p, who), send(rust, m, p, who)
    if a != b:
        print(f"DIFF {m} {p} {who}\n  rails {a}\n  rust  {b}")
    else:
        same += 1
print(f"{same} of {len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)
