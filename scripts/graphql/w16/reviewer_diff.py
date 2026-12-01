#!/usr/bin/env python3
"""Wave 16 gate 1 for GetStudentAssignment(WithReviewerSubmission).
Args: rails_url rust_url setup.json doc_with_reviewer.graphql"""
import base64, json, sys
sys.path.insert(0, "rust/scripts/graphql-reads")
from gqldiff import run
rails, rust, setup, docf = sys.argv[1:5]
S = json.load(open(setup))
rdoc = open(docf).read()
pdoc = open(docf.replace("_with_reviewer", "")).read()
rid = lambda i: base64.b64encode(f"Submission-{i}".encode()).decode()
cases = []
for k in ("plain", "anon", "unsub"):
    for i in range(3):
        cases.append((f"{k}: reviewer s1 -> s2 #{i+1}", S["s1_pid"], {"assignmentLid": str(S[k]), "submissionID": rid(S[f"{k}_s2"]), "reviewerSubmissionID": rid(S[f"{k}_s1"])}))
    cases.append((f"{k}: reviewer s1 -> s3", S["s1_pid"], {"assignmentLid": str(S[k]), "submissionID": rid(S[f"{k}_s3"]), "reviewerSubmissionID": rid(S[f"{k}_s1"])}))
bad = run(rails.rstrip("/"), rust.rstrip("/"), "GetStudentAssignmentWithReviewerSubmission", rdoc, cases)
bad += run(rails.rstrip("/"), rust.rstrip("/"), "GetStudentAssignment", pdoc, [
    (f"{k}: s1 own", S["s1_pid"], {"assignmentLid": str(S[k]), "submissionID": rid(S[f"{k}_s1"])}) for k in ("plain", "anon")])
sys.exit(1 if bad else 0)
