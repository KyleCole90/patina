#!/usr/bin/env python3
"""Gate 1: peer_review_submissions, Rails vs Rust. Usage: RAILS RUST SETUP_JSON"""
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
P = "include[]=peer_review_submissions"
cases = []
for mode in ["on", "off"]:
    m = s[mode]
    A = f"/api/v1/courses/{m['course']}/assignments"
    for tok in ["teacher", "t1", "t2"]:
        cases += [
            (tok, f"{A}/{m['a']}/submissions/{s['s2']}.json?{P}"),
            (tok, f"{A}/{m['a']}/submissions/{s['s3']}.json?{P}"),
            (tok, f"{A}/{m['plain']}/submissions/{s['s2']}.json?{P}"),
            (tok, f"{A}/{m['nopr']}/submissions/{s['s2']}.json?{P}"),
            (tok, f"{A}/{m['prsa']}/submissions/{s['s1']}.json?{P}"),
            (tok, f"/api/v1/courses/{m['course']}/students/submissions.json?student_ids[]={s['s2']}&{P}"),
        ]
    cases += [("teacher", f"{A}/{m['a']}/submissions/{s['s1']}.json?{P}")]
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
