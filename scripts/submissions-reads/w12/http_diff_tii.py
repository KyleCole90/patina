#!/usr/bin/env python3
"""Gate 1: turnitin_data + quiz preview_url, Rails vs Rust. Usage: RAILS RUST SETUP_JSON"""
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
c = s["course"]
A = f"/api/v1/courses/{c}/assignments"
cases = []
for tok in ["teacher", "t1", "t2"]:
    cases += [
        (tok, f"{A}/{s['a1']}/submissions/{s['s1']}.json"),
        (tok, f"{A}/{s['a1']}/submissions/{s['s2']}.json"),
        (tok, f"{A}/{s['a2']}/submissions/{s['s1']}.json"),
        (tok, f"{A}/{s['a2']}/submissions/{s['s2']}.json"),
        (tok, f"/api/v1/courses/{c}/students/submissions?student_ids[]=all"),
        (tok, f"/api/v1/courses/{c}/students/submissions.json?student_ids[]={s['s1']}&include[]=submission_history"),
        (tok, f"{A}/{s['qa']}/submissions/{s['s1']}.json"),
    ]
# include[]=webhook_info: a submission with only webhook_info, one with legacy data, one with none
for tok in ["teacher", "t1"]:
    for k in ["a1", "a2"]:
        for who in ["s1", "s2"]:
            cases.append((tok, f"{A}/{s[k]}/submissions/{s[who]}.json?include[]=webhook_info"))
cases.append(("teacher", f"{A}/{s['qa']}/submissions/{s['s1']}.json?include[]=webhook_info"))
for tok in ["teacher", "t1", "t2"]:
    for who in ["s1", "s2"]:
        cases.append((tok, f"{A}/{s['a3']}/submissions/{s[who]}.json"))
cases.append(("teacher", f"{A}/{s['a3']}/submissions.json?include[]=submission_history"))
Q = f"/api/v1/courses/{c}/quizzes/{s['quiz']}/submissions"
cases += [("teacher", f"{A}/{s['a1']}/submissions.json"),
          ("teacher", f"{Q}.json?include[]=submission"), ("teacher", f"{Q}.json?include[]=submission&include[]=grading_status"),
          ("teacher", f"{Q}/{s['qs1']}.json?include[]=user&include[]=quiz&include[]=submission"),
          ("t1", f"{Q}/{s['qs1']}.json?include[]=submission"), ("t2", f"{Q}/{s['qs1']}.json?include[]=submission")]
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
