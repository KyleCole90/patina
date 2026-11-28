#!/usr/bin/env python3
"""Gate 1 for GetMentionableUsers. Args: rails rust setup.json doc"""
import json, sys
from gqldiff import run
rails, rust, setup, docf = sys.argv[1:5]
S = json.load(open(setup))
doc = open(docf).read()
v = lambda t, q="": {"discussionTopicId": str(t), "searchTerm": q, "after": None}
cases = [("teacher", S["teacher_pid"], v(S["topic"])), ("student", S["student_pid"], v(S["topic"])),
         ("student search", S["student_pid"], v(S["topic"], "alp")), ("anonymous topic", S["teacher_pid"], v(S["anon"])),
         ("outsider", S["outsider_pid"], v(S["topic"]))]
sys.exit(1 if run(rails.rstrip("/"), rust.rstrip("/"), "GetMentionableUsers", doc, cases) else 0)
