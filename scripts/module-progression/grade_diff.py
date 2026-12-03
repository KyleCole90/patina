"""Gate 1: grades and submissions that run module actions inline
(Submission#update_final_score's multiple_module_actions, submit_homework's
context_module_action, post_submissions' recalculate_module_progressions):
status, body, and every row each request writes (context_module_progressions,
content_tags, stream items, delayed_jobs). Usage: RAILS RUST SETUP_JSON"""
import json, os, sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from grade_diff_common import run_cases
RAILS, RUST, S = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
SUB = "/api/v1/courses/{course}/assignments/{a}/submissions/{s1}"
grade = lambda g: {"submission": {"posted_grade": g}}
cases = [
    ("grade logged out", "PUT", SUB, grade("8"), None),
    ("grade as stranger", "PUT", SUB, grade("8"), "xt"),
    ("grade as student", "PUT", SUB, grade("8"), "st1"),
    ("grade below min_score", "PUT", SUB, grade("3"), "tt"),
    ("grade meets min_score", "PUT", SUB, grade("8"), "tt"),
    ("grade same again", "PUT", SUB, grade("8"), "tt"),
    ("submit b (must_submit, completes A)", "POST", "/api/v1/courses/{course}/assignments/{b}/submissions",
     {"submission": {"submission_type": "online_text_entry", "body": "done"}}, "st1"),
    ("regrade below min_score", "PUT", SUB, grade("2"), "tt"),
    ("excuse s2 on a", "PUT", "/api/v1/courses/{course}/assignments/{a}/submissions/{s2}", {"submission": {"excuse": True}}, "tt"),
    ("excuse s2 on c (no module: control)", "PUT", "/api/v1/courses/{course}/assignments/{c}/submissions/{s2}", {"submission": {"excuse": True}}, "tt"),
    ("submit b as s2", "POST", "/api/v1/courses/{course}/assignments/{b}/submissions",
     {"submission": {"submission_type": "online_text_entry", "body": "s2"}}, "st2"),
    ("graded discussion entry as s1", "POST", "/api/v1/courses/{course}/discussion_topics/{dt}/entries", {"message": "my entry"}, "st1"),
    ("graded discussion entry, no module (control)", "POST", "/api/v1/courses/{course}/discussion_topics/{dt2}/entries", {"message": "ctl"}, "st1"),
    ("graded discussion entry as stranger", "POST", "/api/v1/courses/{course}/discussion_topics/{dt}/entries", {"message": "no"}, "xt"),
    ("grade s2 b", "PUT", "/api/v1/courses/{course}/assignments/{b}/submissions/{s2}", grade("9"), "tt"),
]
sys.exit(0 if run_cases(cases, RAILS, RUST, S) else 1)
