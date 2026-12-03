#!/usr/bin/env python3
"""Gate 1: quiz pages for a quiz id the course doesn't have (RecordNotFound in require_quiz)."""
import json, sys
from lib import run
rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin)
c = s["c"]; missing = s["q"] + 100000
pages = ["", "/edit", "/history", "/statistics", "/moderate", "/read_only", "/submission_html",
         "/submission_versions", "/submissions", "/take"]
cases = []
for p in pages:
    cases.append((f"anon missing{p}", "GET", f"/courses/{c}/quizzes/{missing}{p}", None))
    for who in ("t", "s", "o"):
        cases.append((f"{who} missing{p}", "GET", f"/courses/{c}/quizzes/{missing}{p}", s[who]))
    for who in ("t", "s"):
        cases.append((f"{who} deleted{p}", "GET", f"/courses/{c}/quizzes/{s['d']}{p}", s[who]))
    for who in ("t", "s"):
        cases.append((f"{who} live{p}", "GET", f"/courses/{c}/quizzes/{s['q']}{p}", s[who]))
    cases.append((f"o live{p}", "GET", f"/courses/{c}/quizzes/{s['q']}{p}", s["o"]))
    cases.append((f"s graded{p}", "GET", f"/courses/{c}/quizzes/{s['g']}{p}", s["s"]))
    cases.append((f"t graded{p}", "GET", f"/courses/{c}/quizzes/{s['g']}{p}", s["t"]))
    cases.append((f"s unpublished{p}", "GET", f"/courses/{c}/quizzes/{s['u']}{p}", s["s"]))
    cases.append((f"t course abc{p}", "GET", f"/courses/abc/quizzes/{s['q']}{p}", s["t"]))
    cases.append((f"s course missing{p}", "GET", f"/courses/{c + 100000}/quizzes/{s['q']}{p}", s["s"]))
    cases.append((f"t course deleted{p}", "GET", f"/courses/{s['gone']}/quizzes/{s['gq']}{p}", s["t"]))
    cases.append((f"t abc{p}", "GET", f"/courses/{c}/quizzes/abc{p}", s["t"]))
run(rails, rust, cases)
print("IDS a 0"); print("IDS b 0")
