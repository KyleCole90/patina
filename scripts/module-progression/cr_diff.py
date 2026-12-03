"""Gate 1: grading a conditional release trigger assignment (Progress, the
OverrideHandler job, the inline module action) and its refusals.
Usage: RAILS RUST SETUP_JSON"""
import os, sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import json
from grade_diff_common import run_cases
RAILS, RUST, S = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
SUB = "/api/v1/courses/{course}/assignments/{t}/submissions/{s1}"
grade = lambda g: {"submission": {"posted_grade": g}}
cases = [
    ("grade trigger logged out", "PUT", SUB, grade("8"), None),
    ("grade trigger as stranger", "PUT", SUB, grade("8"), "tok_x"),
    ("grade trigger as student", "PUT", SUB, grade("8"), "tok_s1"),
    ("grade trigger high", "PUT", SUB, grade("8"), "tok_t"),
    ("regrade trigger low", "PUT", SUB, grade("3"), "tok_t"),
    ("grade trigger same", "PUT", SUB, grade("3"), "tok_t"),
    ("grade trigger s2 low", "PUT", "/api/v1/courses/{course}/assignments/{t}/submissions/{s2}", grade("2"), "tok_t"),
    ("excuse trigger s2", "PUT", "/api/v1/courses/{course}/assignments/{t}/submissions/{s2}", {"submission": {"excuse": True}}, "tok_t"),
]
sys.exit(0 if run_cases(cases, RAILS, RUST, S) else 1)
