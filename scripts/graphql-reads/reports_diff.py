#!/usr/bin/env python3
"""Gate 1 for SpeedGrader_LtiAssetReportsQuery with reports. Args: rails rust setup.json doc"""
import json, sys
from gqldiff import run
rails, rust, setup, docf = sys.argv[1:5]
S = json.load(open(setup))
doc = open(docf).read()
v = {"assignmentId": str(S["asg"]), "studentUserId": str(S["s1_id"])}
cases = [("teacher reports", S["teacher_pid"], v), ("student reports", S["student_pid"], v)]
sys.exit(1 if run(rails.rstrip("/"), rust.rstrip("/"), "SpeedGrader_LtiAssetReportsQuery", doc, cases) else 0)
