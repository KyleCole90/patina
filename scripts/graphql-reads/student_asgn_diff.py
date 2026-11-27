#!/usr/bin/env python3
"""Gate 1 for GetStudentAssignment. Args: rails_url rust_url setup.json doc.graphql"""
import base64, json, sys
from gqldiff import run
rails, rust, setup, docf = sys.argv[1:5]
S = json.load(open(setup))
doc = open(docf).read()
rid = lambda i: base64.b64encode(f"Submission-{i}".encode()).decode()
cases = []
for name, (aid, sid) in S["cases"].items():
    cases.append((f"student {name}", S["student_pid"], {"assignmentLid": str(aid), "submissionID": rid(sid)}))
aid, sid = S["cases"]["open"]
cases.append(("other student refused", S["other_pid"], {"assignmentLid": str(aid), "submissionID": rid(sid)}))
cases.append(("teacher", S["teacher_pid"], {"assignmentLid": str(aid), "submissionID": rid(sid)}))
sys.exit(1 if run(rails.rstrip("/"), rust.rstrip("/"), "GetStudentAssignment", doc, cases) else 0)
