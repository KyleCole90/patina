#!/usr/bin/env python3
"""Gate 1 for GetCourseAlignmentStatsQuery. Args: rails rust setup.json doc"""
import json, sys
from gqldiff import run
rails, rust, setup, docf = sys.argv[1:5]
S = json.load(open(setup))
doc = open(docf).read()
v = {"id": str(S["course_id"])}
cases = [("teacher", S["teacher_pid"], v), ("student (no manage_outcomes)", S["student_pid"], v),
         ("outsider refused", S["outsider_pid"], v), ("missing course", S["teacher_pid"], {"id": "999999999"})]
sys.exit(1 if run(rails.rstrip("/"), rust.rstrip("/"), "GetCourseAlignmentStatsQuery", doc, cases) else 0)
