#!/usr/bin/env python3
"""Wave 16 gate 1 for GetProgressOverview with several ids.
Args: rails_url rust_url setup.json doc.graphql"""
import json, sys
sys.path.insert(0, "rust/scripts/graphql-reads")
from gqldiff import run
rails, rust, setup, docf = sys.argv[1:5]
S = json.load(open(setup))
doc = open(docf).read()
ids = [str(i) for i in S["course_ids"]]
st = str(S["student_id"])
cases = []
for i in range(3):
    cases.append((f"student 5 courses #{i+1}", S["student_pid"], {"courseIds": ids}))
cases += [
    ("student reversed ids", S["student_pid"], {"courseIds": list(reversed(ids))}),
    ("student with a hidden course", S["student_pid"], {"courseIds": ids[:2] + [str(S["hidden_id"])]}),
    ("student duplicate id", S["student_pid"], {"courseIds": [ids[0], ids[0], ids[1]]}),
    ("student equal names", S["student_pid"], {"courseIds": [str(i) for i in S["twin_ids"]]}),
    ("observer of student", S["observer_pid"], {"courseIds": ids, "observedUserId": st}),
    ("teacher", S["teacher_pid"], {"courseIds": ids}),
]
sys.exit(1 if run(rails.rstrip("/"), rust.rstrip("/"), "GetProgressOverview", doc, cases) else 0)
