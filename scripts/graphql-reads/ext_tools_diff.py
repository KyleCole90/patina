#!/usr/bin/env python3
"""Gate 1 for GetExternalToolsQuery. Args: rails rust setup.json doc"""
import json, sys
from gqldiff import run
rails, rust, setup, docf = sys.argv[1:5]
S = json.load(open(setup))
doc = open(docf).read()
v = lambda c: {"courseId": str(c), "searchTerm": "", "after": None}
cases = [("teacher no tools", S["teacher_pid"], v(S["plain"])), ("teacher with tool", S["teacher_pid"], v(S["tooled"])),
         ("outsider refused", S["outsider_pid"], v(S["plain"]))]
sys.exit(1 if run(rails.rstrip("/"), rust.rstrip("/"), "GetExternalToolsQuery", doc, cases) else 0)
