#!/usr/bin/env python3
"""graphql-exec gate 1. Args: rails rust setup.json variants.jsonl [filter]
Each query variant from variants.py, for teacher, student, outsider and
logged out: status and body text compared (key order included), and who
served it (served.py). Mutations are skipped here (they write)."""
import json, os, sys, urllib.request, urllib.error
sys.path.insert(0, "rust/scripts")
from served import rust_served
rails, rust, setup, vfile = sys.argv[1:5]
flt = sys.argv[5] if len(sys.argv) > 5 else ""
ONLY = os.environ.get("ONLY", "")
S = json.load(open(setup))
FILL = {"courseId": S["course"], "courseID": S["course"], "userId": S["student_id"], "userID": S["student_id"],
        "studentId": S["student_id"], "studentUserId": S["student_id"], "observedUserId": S["student_id"],
        "assignmentId": S["assignment"], "assignmentLid": S["assignment"], "assignmentID": S["assignment"],
        "submissionId": S["submission"], "submissionID": S["submission"], "discussionTopicId": S["topic"],
        "discussionID": S["topic"], "moduleId": S["module"], "groupId": S["group"], "accountId": S["root"],
        "context": f"course_{S['course']}", "courseContextCode": f"course_{S['course']}"}
if os.environ.get("BADID") is not None:
    # gate 1 for bad ids: course and assignment ids Rails answers null or Invalid input for
    for k in ("courseId", "courseID", "assignmentId", "assignmentLid", "assignmentID"):
        FILL[k] = os.environ["BADID"]
users = [("teacher", S["teacher_pid"]), ("student", S["student_pid"]), ("outsider", S["outsider_pid"]), ("logged out", "")]

def send(base, pid, op, doc, v):
    body = json.dumps({"operationName": op, "query": doc, "variables": v}).encode()
    h = {"Host": "www.example.com", "Content-Type": "application/json", "Accept": "application/json",
         "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "0"}
    if pid: h["X-Canvas-Test-Pseudonym"] = str(pid)
    req = urllib.request.Request(f"{base}/api/graphql", data=body, method="POST", headers=h)
    try:
        with urllib.request.urlopen(req, timeout=120) as r: return r.status, r.read().decode(), r.headers
    except urllib.error.HTTPError as e: return e.code, e.read().decode(), e.headers

def norm(b):
    try: v = json.loads(b)
    except Exception: return b
    if isinstance(v, dict) and "error_report_id" in v: v["error_report_id"] = "<id>"
    return json.dumps(v)

ok = bad = served = skipped = 0
for line in open(vfile):
    V = json.loads(line)
    if V["mutation"] or flt not in V["op"]: continue
    v = {}
    for n, ty in V["vars"]:
        if n in FILL: v[n] = str(FILL[n])
        elif ty.endswith("!"): v = None; break
    if v is None: skipped += 1; continue
    for who, pid in users:
        if ONLY:
            # one server alone, for the rows it writes (gate1.sh ONLY=rails|rust)
            send(rails if ONLY == "rails" else rust, pid, V["op"], V["doc"], v)
            continue
        rs, rb, _ = send(rails, pid, V["op"], V["doc"], v)
        us, ub, uh = send(rust, pid, V["op"], V["doc"], v)
        by = rust_served(uh)
        served += bool(by)
        label = f"{V['op']} {V['kind']} {who} ({'rust' if by else 'rails'})"
        if rs != us or norm(rb) != norm(ub):
            bad += 1; print(f"DIFF {label}: {rs} vs {us}\n  rails {norm(rb)[:400]}\n  rust  {norm(ub)[:400]}")
        else:
            ok += 1; print(f"OK   {label} {rs} {norm(rb)[:100]}")
print(f"SUMMARY: {ok}/{ok + bad} identical, {served} served by Rust, {skipped} variants skipped (variables)")
sys.exit(1 if bad else 0)
