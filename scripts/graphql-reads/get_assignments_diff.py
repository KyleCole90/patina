#!/usr/bin/env python3
"""Gate 1 for GetAssignments. Args: rails_url rust_url setup.json doc.graphql"""
import json, sys
sys.path.insert(0, sys.path[0])
from gqldiff import run
rails, rust, setup, docf = sys.argv[1:5]
S = json.load(open(setup))
doc = open(docf).read()
base = {"courseID": str(S["course_id"]), "studentId": str(S["student_id"])}
v_all = dict(base, gradingPeriodID=None)
cases = [
    ("student all", S["student_pid"], v_all),
    ("student past gp", S["student_pid"], dict(base, gradingPeriodID=str(S["past_gp"]))),
    ("student current gp", S["student_pid"], dict(base, gradingPeriodID=str(S["current_gp"]))),
    ("observer all", S["observer_pid"], v_all),
    ("teacher all", S["teacher_pid"], v_all),
    ("outsider refused", S["outsider_pid"], v_all),
    ("student bad course", S["student_pid"], dict(v_all, courseID="999999999")),
]
sys.exit(1 if run(rails.rstrip("/"), rust.rstrip("/"), "GetAssignments", doc, cases) else 0)
