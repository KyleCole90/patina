#!/usr/bin/env python3
"""Gate 1 for GetDiscussionQuery overrides and message content. Args: rails rust setup.json doc"""
import json, sys
from gqldiff import run
rails, rust, setup, docf = sys.argv[1:5]
S = json.load(open(setup))
doc = open(docf).read()
v = lambda t: {"discussionID": str(t), "perPage": 50}
cases = [("s1 section override", S["s1_pid"], v(S["topic"])), ("s2 adhoc override", S["s2_pid"], v(S["topic"])),
         ("s3 no override", S["s3_pid"], v(S["topic"])), ("teacher", S["teacher_pid"], v(S["topic"])),
         ("s1 rich message", S["s1_pid"], v(S["rich"])), ("teacher rich message", S["teacher_pid"], v(S["rich"]))]
sys.exit(1 if run(rails.rstrip("/"), rust.rstrip("/"), "GetDiscussionQuery", doc, cases) else 0)
