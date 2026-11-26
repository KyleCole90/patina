#!/usr/bin/env python3
"""Gate 1 for course_json current_grading_period_scores with grading
periods: sends the courses API reads to Rails and Rust on the same DB state
and diffs status, headers and body. Usage: http_diff_periods.py RAILS RUST SETUP_JSON"""
import json, sys, urllib.request, urllib.error

rails, rust, s = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
HEADERS = ["content-type", "link"]

def send(base, path, who):
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Reset": "1"}
    if who:
        h["Authorization"] = "Bearer " + s["tokens"][who]
    req = urllib.request.Request(base + path, headers=h)
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read()

incs = ["include[]=total_scores&include[]=current_grading_period_scores",
        "include[]=current_grading_period_scores&include[]=total_scores",
        "include[]=current_grading_period_scores", "include[]=total_scores"]
reqs = []
for who in ["student", "teacher"]:
    for inc in incs:
        reqs.append((who, f"/api/v1/courses?{inc}"))
for who in ["student", "teacher", "admin", "outsider"]:
    for c in s["courses"]:
        reqs.append((who, f"/api/v1/courses/{c}?{incs[0]}"))

same = 0
for who, path in reqs:
    a, b = send(rails, path, who), send(rust, path, who)
    probs = [f"status {a[0]} vs {b[0]}"] if a[0] != b[0] else []
    probs += [f"{h}: {a[1].get(h)!r} vs {b[1].get(h)!r}" for h in HEADERS if a[1].get(h) != b[1].get(h)]
    try:
        ja, jb = json.loads(a[2] or b"null"), json.loads(b[2] or b"null")
    except ValueError:
        ja, jb = a[2], b[2]
    if ja != jb:
        probs.append(f"body rails {a[2][:600]!r}\n   rust {b[2][:600]!r}")
    if probs:
        print(f"DIFF {who} {path}\n  " + "\n  ".join(probs))
    else:
        same += 1
print(f"{same} of {len(reqs)} identical")
