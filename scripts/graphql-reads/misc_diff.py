#!/usr/bin/env python3
"""Gate 1 for the tail ops. Args: rails rust setup.json doc(any, dir used)"""
import json, os, sys
from gqldiff import run
rails, rust, setup, docf = sys.argv[1:5]
S = json.load(open(setup))
d = os.path.dirname(docf)
doc = lambda n: open(os.path.join(d, n)).read()
R, U = rails.rstrip("/"), rust.rstrip("/")
bad = run(R, U, "GetTotalRecipients", doc("total_recipients.graphql"),
          [("teacher diff tag", S["teacher_pid"], {"userID": str(S["teacher_id"]), "context": f"differentiation_tag_{S['tag']}"}),
           ("student diff tag", S["student_pid"], {"userID": str(S["s1_id"]), "context": f"differentiation_tag_{S['tag']}"})])
bad += run(R, U, "SpeedGrader_LtiAssetProcessorsQuery", doc("lti_processors.graphql"),
           [("teacher processors", S["teacher_pid"], {"assignmentId": str(S["asg"])})])
bad += run(R, U, "SpeedGrader_LtiAssetReportsQuery", doc("lti_reports.graphql"),
           [("teacher reports", S["teacher_pid"], {"assignmentId": str(S["asg"]), "studentUserId": str(S["s1_id"])}),
            ("student reports", S["student_pid"], {"assignmentId": str(S["asg"]), "studentUserId": str(S["s1_id"])})])
bad += run(R, U, "GetInboxSubmissionComments", doc("inbox_submission_comments.graphql"),
           [("teacher thread", S["teacher_pid"], {"submissionID": str(S["csub"]), "sort": "desc", "allComments": True}),
            ("student thread", S["student_pid"], {"submissionID": str(S["csub"]), "sort": "desc", "allComments": True})])
sys.exit(1 if bad else 0)
