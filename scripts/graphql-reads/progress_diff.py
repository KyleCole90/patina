#!/usr/bin/env python3
"""Gate 1 for GetProgressOverview. Args: rails_url rust_url setup.json doc.graphql"""
import json, sys
from gqldiff import run
rails, rust, setup, docf = sys.argv[1:5]
S = json.load(open(setup))
doc = open(docf).read()
c = [str(S["course_id"])]
st = str(S["student_id"])
cases = [
    ("student", S["student_pid"], {"courseIds": c}),
    ("student observedUserId null", S["student_pid"], {"courseIds": c, "observedUserId": None}),
    ("observer of student", S["observer_pid"], {"courseIds": c, "observedUserId": st}),
    ("observer no observedUserId", S["observer_pid"], {"courseIds": c}),
    ("teacher", S["teacher_pid"], {"courseIds": c}),
    ("teacher with observedUserId", S["teacher_pid"], {"courseIds": c, "observedUserId": st}),
    ("outsider refused", S["outsider_pid"], {"courseIds": c}),
]
sys.exit(1 if run(rails.rstrip("/"), rust.rstrip("/"), "GetProgressOverview", doc, cases) else 0)
