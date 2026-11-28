#!/usr/bin/env python3
"""Gate 1 for GetRecipientsObservers. Args: rails rust setup.json doc"""
import json, sys
from gqldiff import run
rails, rust, setup, docf = sys.argv[1:5]
S = json.load(open(setup))
doc = open(docf).read()
cc = f"course_{S['course_id']}"
t = lambda r: {"userID": str(S["teacher_id"]), "contextCode": cc, "recipientIds": r, "after": None}
cases = [
    ("teacher -> all students", S["teacher_pid"], t([f"{cc}_students"])),
    ("teacher -> one student", S["teacher_pid"], t([str(S["student_id"])])),
    ("teacher -> unobserved student", S["teacher_pid"], t([str(S["s3_id"])])),
    ("student -> classmates", S["student_pid"], {"userID": str(S["student_id"]), "contextCode": cc, "recipientIds": [f"{cc}_students"], "after": None}),
    ("non-course context", S["teacher_pid"], dict(t([f"{cc}_students"]), contextCode=f"user_{S['teacher_id']}")),
]
sys.exit(1 if run(rails.rstrip("/"), rust.rstrip("/"), "GetRecipientsObservers", doc, cases) else 0)
