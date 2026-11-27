#!/usr/bin/env python3
"""Gate 1 for SearchOutcomeAlignmentsQuery. Args: rails rust setup.json doc"""
import json, sys
from gqldiff import run
rails, rust, setup, docf = sys.argv[1:5]
S = json.load(open(setup))
doc = open(docf).read()
base = {"id": str(S["group_id"]), "outcomesContextType": "Course", "outcomesContextId": str(S["course_id"])}
cases = [(f"teacher {f}", S["teacher_pid"], dict(base, searchFilter=f)) for f in ["ALL_OUTCOMES", "WITH_ALIGNMENTS", "NO_ALIGNMENTS"]]
cases += [("student (read only)", S["student_pid"], dict(base, searchFilter="ALL_OUTCOMES")),
          ("outsider refused", S["outsider_pid"], dict(base, searchFilter="ALL_OUTCOMES"))]
sys.exit(1 if run(rails.rstrip("/"), rust.rstrip("/"), "SearchOutcomeAlignmentsQuery", doc, cases) else 0)
