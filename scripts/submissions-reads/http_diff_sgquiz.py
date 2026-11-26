#!/usr/bin/env python3
"""Gate 1: speed_grader.json for classic quiz assignments, Rails vs Rust.
Usage: http_diff_sgquiz.py RAILS RUST SETUP_JSON"""
import json, sys, urllib.request, urllib.error

rails, rust, s = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])

def get(base, path, tok):
    h = {"Host": "www.example.com", "Authorization": "Bearer " + s[tok]}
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

c = s["course"]
cases = []
for asg in [s["a1"], s["a2"]]:
    base = f"/courses/{c}/gradebook/speed_grader.json?assignment_id={asg}"
    cases += [("teacher", base), ("teacher", f"{base}&student_id={s['s1']}"), ("ta", base),
              ("ta", f"{base}&student_id={s['s3']}"), ("t1", base)]

same = 0
for tok, path in cases:
    a, b = get(rails, path, tok), get(rust, path, tok)
    if a == b:
        same += 1
    else:
        print("DIFF", tok, path, a[0], b[0])
        walk(a[2], b[2])
print(f"{same} of {len(cases)} identical")
