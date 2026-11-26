#!/usr/bin/env python3
"""Parity for PeerReviewSubAssignment serialization with include_discussion_topic.
Usage: http_diff.py RAILS_URL RUST_URL FIXTURES_JSON NOW"""
import json, sys, urllib.error, urllib.request

rails, rust, fx, now = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3])), sys.argv[4]

def get(base, path, who):
    h = {
        "Host": "www.example.com",
        "Accept": "application/json",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": now,
        "X-Canvas-Test-Time-Frozen": "1",
    }
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(fx[who])
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h), timeout=60)
        return r.status, json.loads(r.read().decode("utf-8"))
    except urllib.error.HTTPError as e:
        raw = e.read().decode("utf-8", "replace")
        try:
            return e.code, json.loads(raw)
        except Exception:
            return e.code, raw

cid = fx["course_id"]
sid = fx["student_id"]
cases = [
    ("ag_teacher", "teacher", f"/api/v1/courses/{cid}/assignment_groups?include[]=assignments&include[]=discussion_topic"),
    ("ag_student", "student", f"/api/v1/courses/{cid}/assignment_groups?include[]=assignments&include[]=discussion_topic"),
    ("ag_outsider", "outsider", f"/api/v1/courses/{cid}/assignment_groups?include[]=assignments&include[]=discussion_topic"),
    ("asg_teacher", "teacher", f"/api/v1/courses/{cid}/assignments?include[]=discussion_topic"),
    ("asg_student", "student", f"/api/v1/courses/{cid}/assignments?include[]=discussion_topic"),
    ("todo_teacher", "teacher", "/api/v1/users/self/todo"),
    ("todo_student", "student", "/api/v1/users/self/todo"),
    ("missing_student", "student", f"/api/v1/users/{sid}/missing_submissions"),
    ("missing_outsider", "outsider", f"/api/v1/users/{sid}/missing_submissions"),
]

ok = 0
for name, who, path in cases:
    sx, bx = get(rails, path, who)
    sy, by = get(rust, path, who)
    if sx == sy and bx == by:
        ok += 1
    else:
        print(f"DIFF {name}: status {sx}/{sy}")
        print(f"  rails={json.dumps(bx, sort_keys=True)[:400]}")
        print(f"  rust ={json.dumps(by, sort_keys=True)[:400]}")
print(f"{ok} of {len(cases)} identical")
sys.exit(0 if ok == len(cases) else 1)
