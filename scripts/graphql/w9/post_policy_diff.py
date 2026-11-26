#!/usr/bin/env python3
"""Gate 1: SetAssignmentPostPolicy scheduled release, twin fixtures."""
import datetime as dt
import json
import sys
import urllib.error
import urllib.request

rails, rust, setup = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
DOC = """
  mutation SetAssignmentPostPolicy($assignmentId: ID!, $postManually: Boolean!, $postCommentsAt: String, $postGradesAt: String) {
    setAssignmentPostPolicy(input: {assignmentId: $assignmentId, postManually: $postManually, postCommentsAt: $postCommentsAt, postGradesAt: $postGradesAt}) {
      postPolicy {
        postManually
      }
      errors {
        attribute
        message
      }
    }
  }
"""
now = dt.datetime.now(dt.timezone.utc).replace(microsecond=0)
def iso(days=0, minutes=0):
    t = now + dt.timedelta(days=days, minutes=minutes)
    return t.strftime("%Y-%m-%dT%H:%M:%S.000Z")

def post(base, pid, variables):
    h = {"Host": "www.example.com", "Content-Type": "application/json", "Accept": "application/json",
         "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "0", "X-Canvas-Test-Pseudonym": str(pid)}
    body = json.dumps({"operationName": "SetAssignmentPostPolicy", "query": DOC, "variables": variables}).encode()
    req = urllib.request.Request(base + "/api/graphql", data=body, headers=h, method="POST")
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers.get("content-type"), json.loads(r.read())

# (label, who, assignment key, vars)
cases = [
    ("shared 2d", "teacher", "a_id", dict(postManually=True, postCommentsAt=iso(2), postGradesAt=iso(2))),
    ("same again (no change)", "teacher", "a_id", dict(postManually=True, postCommentsAt=iso(2), postGradesAt=iso(2))),
    ("separate 1d/3d", "teacher", "a_id", dict(postManually=True, postCommentsAt=iso(1), postGradesAt=iso(3))),
    ("update grades only 7d", "teacher", "a_id", dict(postManually=True, postCommentsAt=iso(1), postGradesAt=iso(7))),
    ("remove (blank)", "teacher", "a_id", dict(postManually=True, postCommentsAt=None, postGradesAt=None)),
    ("remove again (none)", "teacher", "a_id", dict(postManually=True, postCommentsAt="", postGradesAt=None)),
    ("new on b", "teacher", "b_id", dict(postManually=True, postCommentsAt=iso(2), postGradesAt=iso(5))),
    ("b automatic drops sched", "teacher", "b_id", dict(postManually=False, postCommentsAt=None, postGradesAt=None)),
    ("student refused", "student", "a_id", dict(postManually=True, postCommentsAt=iso(2), postGradesAt=iso(2))),
    ("relay id", "teacher", "b_id", dict(postManually=True, postCommentsAt=iso(4), postGradesAt=iso(4))),
]
ok = 0
for label, who, key, v in cases:
    res = []
    for base, env in ((rails, setup["rails"]), (rust, setup["rust"])):
        vv = dict(v, assignmentId=str(env[key]))
        res.append(post(base, env[f"{who}_pid"], vv))
    if res[0] == res[1]:
        ok += 1
        print(f"SAME {label}: {res[0][0]} {json.dumps(res[0][2])[:120]}")
    else:
        print(f"DIFF {label}:\n  rails={res[0]}\n  rust={res[1]}")
print(f"SUMMARY: {ok}/{len(cases)} identical")
