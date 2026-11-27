#!/usr/bin/env python3
"""Gate 1 for StudentContextCard. Args: rails_url rust_url setup.json doc.graphql"""
import json, sys
from gqldiff import run
rails, rust, setup, docf = sys.argv[1:5]
S = json.load(open(setup))
doc = open(docf).read()
v = {"courseId": str(S["course_id"]), "studentId": str(S["student_id"])}
cases = [
    ("teacher", S["teacher_pid"], v),
    ("account admin", S["admin_pid"], v),
    ("student self", S["student_pid"], v),
    ("outsider refused", S["outsider_pid"], v),
]
sys.exit(1 if run(rails.rstrip("/"), rust.rstrip("/"), "StudentContextCard", doc, cases) else 0)
