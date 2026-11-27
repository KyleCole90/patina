#!/usr/bin/env python3
"""Gate 1 for GetStudentAssignment(+WithReviewerSubmission). Args: rails rust setup.json reviewer_doc"""
import base64, json, sys
from gqldiff import run
rails, rust, setup, docf = sys.argv[1:5]
S = json.load(open(setup))
rdoc = open(docf).read()
pdoc = open(docf.replace("_with_reviewer", "")).read()
rid = lambda i: base64.b64encode(f"Submission-{i}".encode()).decode()
aid = str(S["assignment_id"])
bad = run(rails.rstrip("/"), rust.rstrip("/"), "GetStudentAssignmentWithReviewerSubmission", rdoc, [
    ("reviewer s1 -> s2", S["s1_pid"], {"assignmentLid": aid, "submissionID": rid(S["s2_sub"]), "reviewerSubmissionID": rid(S["s1_sub"])}),
    ("s3 not a reviewer refused", S["s3_pid"], {"assignmentLid": aid, "submissionID": rid(S["s2_sub"]), "reviewerSubmissionID": rid(S["s3_sub"])}),
])
bad += run(rails.rstrip("/"), rust.rstrip("/"), "GetStudentAssignment", pdoc, [
    ("s1 own peer review assignment", S["s1_pid"], {"assignmentLid": aid, "submissionID": rid(S["s1_sub"])}),
    ("s3 own (no reviews)", S["s3_pid"], {"assignmentLid": aid, "submissionID": rid(S["s3_sub"])}),
])
sys.exit(1 if bad else 0)
