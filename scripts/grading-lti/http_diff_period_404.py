#!/usr/bin/env python3
"""Gate 1 for grading period routing 404s (show/update/destroy)."""
import json, sys, urllib.error, urllib.request

rails, rust, s = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))


def send(base, method, path, who, body=None):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "Accept": "application/json",
         "X-Canvas-Test-Domain-Root-Account": str(s["root_id"])}
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(s[who + "_p"])
    data = None
    if body is not None:
        data = json.dumps(body).encode()
        h["Content-Type"] = "application/json"
    req = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers.get("content-type"), r.read()


c = s["course_id"]
upd = {"grading_periods": [{"title": "x"}]}
cases = []
for pid in (999999, s["foreign_id"]):
    for who in ("teacher", "outsider", None):
        cases.append(("GET", f"/api/v1/courses/{c}/grading_periods/{pid}", who, None))
        cases.append(("PUT", f"/api/v1/courses/{c}/grading_periods/{pid}", who, upd))
        cases.append(("DELETE", f"/api/v1/courses/{c}/grading_periods/{pid}", who, None))
cases.append(("GET", f"/api/v1/courses/{c}/grading_periods/{s['own_id']}", "outsider", None))
same = 0
for m, p, who, body in cases:
    a, b = send(rails, m, p, who, body), send(rust, m, p, who, body)
    if a != b:
        print(f"DIFF {m} {p} {who}\n  rails {a}\n  rust  {b}")
    else:
        same += 1
print(f"{same} of {len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)
