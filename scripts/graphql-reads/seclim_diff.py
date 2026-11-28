#!/usr/bin/env python3
"""Gate 1 for section-limited roster queries and provisional grader comments. Args: rails rust setup.json doc"""
import json, os, sys
from gqldiff import run
rails, rust, setup, docf = sys.argv[1:5]
S = json.load(open(setup))
d = os.path.dirname(docf)
doc = lambda n: open(os.path.join(d, n)).read()
c = str(S["course_id"])
bad = 0
for who in ["teacher", "ta", "lteacher"]:
    bad += run(rails.rstrip("/"), rust.rstrip("/"), "GetCourseQuery", doc("get_course_apollo.graphql"),
               [(f"{who} course", S[f"{who}_pid"], {"courseId": c})])
    bad += run(rails.rstrip("/"), rust.rstrip("/"), "Selective_Release_GetStudentsQuery", doc("selective_students.graphql"),
               [(f"{who} students", S[f"{who}_pid"], {"courseId": c})])
bad += run(rails.rstrip("/"), rust.rstrip("/"), "GradebookSubmissionCommentsQuery", doc("gb_comments.graphql"),
           [("provisional grader comments", S["grader_pid"], {"courseId": c, "submissionId": str(S["mod_sub"])})])
sys.exit(1 if bad else 0)
