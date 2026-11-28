#!/usr/bin/env python3
"""Gate 1 for the gradebook queries. Args: rails rust setup.json gb_assignments.graphql"""
import json, os, sys
from gqldiff import run
rails, rust, setup, docf = sys.argv[1:5]
S = json.load(open(setup))
d = os.path.dirname(docf)
doc = lambda n: open(os.path.join(d, n)).read()
c = str(S["course_id"])
bad = run(rails.rstrip("/"), rust.rstrip("/"), "GradebookAssignmentsQuery", doc("gb_assignments.graphql"),
          [("teacher assignments", S["teacher_pid"], {"courseId": c})])
bad += run(rails.rstrip("/"), rust.rstrip("/"), "GradebookStudentQuery", doc("gb_student.graphql"),
           [("teacher student", S["teacher_pid"], {"courseId": c, "userId": str(S["s1_id"])}),
            ("student self", S["student_pid"], {"courseId": c, "userId": str(S["s1_id"])})])
bad += run(rails.rstrip("/"), rust.rstrip("/"), "GradebookSubmissionCommentsQuery", doc("gb_comments.graphql"),
           [("teacher moderated comments", S["teacher_pid"], {"courseId": c, "submissionId": str(S["mod_sub"])}),
            ("student moderated comments", S["student_pid"], {"courseId": c, "submissionId": str(S["mod_sub"])})])
bad += run(rails.rstrip("/"), rust.rstrip("/"), "GradebookSubmissionsQuery", doc("gb_submissions.graphql"),
           [("teacher submissions", S["teacher_pid"], {"courseId": c})])
sys.exit(1 if bad else 0)
