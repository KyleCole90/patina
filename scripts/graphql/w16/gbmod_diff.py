#!/usr/bin/env python3
"""Wave 16 gate 1, gradebook submissions on an unpublished moderated assignment.
Args: rails rust setup.json gb_submissions.graphql (gb_student.graphql beside it)"""
import json, os, sys
sys.path.insert(0, "rust/scripts/graphql-reads")
from gqldiff import run
rails, rust, setup, docf = sys.argv[1:5]
S = json.load(open(setup))
d = os.path.dirname(docf)
doc = lambda n: open(os.path.join(d, n)).read()
c = str(S["course_id"])
bad = run(rails.rstrip("/"), rust.rstrip("/"), "GradebookSubmissionsQuery", doc("gb_submissions.graphql"),
          [(f"teacher submissions #{i+1}", S["teacher_pid"], {"courseId": c}) for i in range(3)])
bad += run(rails.rstrip("/"), rust.rstrip("/"), "GradebookStudentQuery", doc("gb_student.graphql"),
           [(f"teacher student s1 #{i+1}", S["teacher_pid"], {"courseId": c, "userId": str(S["s1_id"])}) for i in range(3)]
           + [("teacher student s3", S["teacher_pid"], {"courseId": c, "userId": str(S["s3_id"])}),
              ("student self", S["s1_pid"], {"courseId": c, "userId": str(S["s1_id"])})])
sys.exit(1 if bad else 0)
