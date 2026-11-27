#!/usr/bin/env python3
"""Gate 1: quiz submission_history, Rails vs Rust. Usage: RAILS RUST SETUP_JSON"""
import json, sys, urllib.request, urllib.error
rails, rust, s = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
def get(base, path, tok):
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Pseudonym": str(s[tok])}
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    body = r.read()
    try:
        body = json.loads(body)
    except Exception:
        pass
    return r.status, r.headers.get("content-type"), body
def walk(x, y, path=""):
    if type(x) != type(y) or not isinstance(x, (dict, list)):
        if x != y:
            print("   ", path, json.dumps(x)[:300], "|", json.dumps(y)[:300])
        return
    if isinstance(x, dict):
        for k in sorted(set(x) | set(y)):
            walk(x.get(k), y.get(k), path + "/" + k)
    else:
        if len(x) != len(y):
            print("   ", path, "len", len(x), len(y))
        for i, (u, v) in enumerate(zip(x, y)):
            walk(u, v, f"{path}[{i}]")
c, a = s["course"], s["a"]
H = "include[]=submission_history"
cases = [
    ("teacher", f"/api/v1/courses/{c}/assignments/{a}/submissions.json?{H}"),
    ("teacher", f"/api/v1/courses/{c}/assignments/{a}/submissions.json?{H}&include[]=submission_comments&include[]=rubric_assessment"),
    ("teacher", f"/api/v1/courses/{c}/assignments/{a}/submissions/{s['s1']}.json?include%5B%5D=submission_history"),
    ("teacher", f"/api/v1/courses/{c}/assignments/{a}/submissions/{s['s3']}.json?{H}"),
    ("teacher", f"/api/v1/courses/{c}/students/submissions.json?student_ids[]={s['s1']}&{H}"),
    ("teacher", f"/api/v1/courses/{c}/students/submissions.json?student_ids[]={s['s1']}&{H}&grouped=1"),
    ("t1", f"/api/v1/courses/{c}/assignments/{a}/submissions/{s['s1']}.json?{H}"),
    ("t1", f"/api/v1/courses/{c}/students/submissions.json?{H}"),
    ("t2", f"/api/v1/courses/{c}/assignments/{a}/submissions/{s['s1']}.json?{H}"),  # refused
]
same = 0
for tok, path in cases:
    x, y = get(rails, path, tok), get(rust, path, tok)
    if x == y:
        same += 1
        print("same", x[0], tok, path)
    else:
        print("DIFF", tok, path, x[0], y[0])
        walk(x[2], y[2])
print(f"{same} of {len(cases)} identical")
