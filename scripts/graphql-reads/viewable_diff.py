#!/usr/bin/env python3
"""Gate 1 for ViewableSubmissionsQuery. Args: rails rust setup.json doc"""
import json, sys
from gqldiff import run
rails, rust, setup, docf = sys.argv[1:5]
S = json.load(open(setup))
doc = open(docf).read()
t = lambda f, sort="desc": {"allComments": True, "userID": str(S["teacher_id"]), "filter": f, "sort": sort}
cases = [
    ("teacher all", S["teacher_pid"], t([])),
    ("teacher user filter", S["teacher_pid"], t([f"user_{S['s2_id']}"])),
    ("teacher course filter", S["teacher_pid"], t([f"course_{S['c1']}"])),
    ("teacher asc", S["teacher_pid"], t([], "asc")),
    ("student own", S["s1_pid"], {"allComments": True, "userID": str(S["s1_id"]), "filter": [], "sort": "desc"}),
]
sys.exit(1 if run(rails.rstrip("/"), rust.rstrip("/"), "ViewableSubmissionsQuery", doc, cases) else 0)
