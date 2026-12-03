#!/usr/bin/env python3
"""graphql-b gate 1. Args: rails rust setup.json mode (vars|forced)
vars: required variables absent or null, for several users and logged out.
forced: comment_bank_items raises (see forced.sql); bodies compared with
error_report_id masked (the ids differ by construction)."""
import json, re, sys
sys.path.insert(0, "rust/scripts/graphql-reads")
sys.path.insert(0, "rust/scripts")
import gqldiff
from gqldiff import post, paths
rails, rust, setup, mode = sys.argv[1:5]
S = json.load(open(setup))
src = open("rust/crates/web/src/routes/graphql/ops_modules.rs").read()
course_name = re.search(r'const DOC_GET_COURSE_NAME: &str = r#"(.*?)"#;', src, re.S).group(1)
cb = open("rust/scripts/graphql-reads/comment_bank_count.graphql").read()
lti = open("rust/scripts/graphql-reads/lti_processors.graphql").read()
users = [("teacher", S["teacher_pid"]), ("student", S["student_pid"]), ("outsider", S["outsider_pid"]), ("logged out", "")]

import urllib.request, urllib.error
def send(base, pid, op, doc, v):
    body = json.dumps({"operationName": op, "query": doc, "variables": v}).encode()
    h = {"Host": "www.example.com", "Content-Type": "application/json", "Accept": "application/json",
         "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "0"}
    if pid: h["X-Canvas-Test-Pseudonym"] = str(pid)
    req = urllib.request.Request(f"{base}/api/graphql", data=body, method="POST", headers=h)
    try:
        with urllib.request.urlopen(req, timeout=60) as r:
            return r.status, json.loads(r.read().decode() or "null"), r.headers
    except urllib.error.HTTPError as e:
        return e.code, json.loads(e.read().decode() or "null"), e.headers

if mode == "vars":
    cases = []
    for op, doc, var in [("GetCourseName", course_name, "courseId"),
                         ("SpeedGraderLegacy_CommentBankItemsCount", cb, "userId"),
                         ("SpeedGrader_LtiAssetProcessorsQuery", lti, "assignmentId")]:
        for who, pid in users:
            cases += [(f"{op} {who} absent", pid, op, doc, {}), (f"{op} {who} null", pid, op, doc, {var: None})]
else:
    cases = [(f"forced {who}", pid, "SpeedGraderLegacy_CommentBankItemsCount", cb, {"userId": str(S["teacher_id"])}) for who, pid in users]

ok = bad = 0
for label, pid, op, doc, v in cases:
    rs, rb, _ = send(rails, pid, op, doc, v)
    us, ub, uh = send(rust, pid, op, doc, v)
    print("RID", uh.get("X-Request-Context-Id"))
    for b in (rb, ub):
        if isinstance(b, dict) and "error_report_id" in b: b["error_report_id"] = "<id>"
    if rs != us or rb != ub:
        bad += 1; print(f"DIFF {label}: {rs} vs {us}")
        for line in paths(rb, ub)[:20]: print("  ", line)
    else:
        ok += 1; print(f"OK   {label} ({rs}) {json.dumps(rb)[:140]}")
print(f"SUMMARY {mode}: {ok}/{ok + bad} identical")
sys.exit(1 if bad else 0)
