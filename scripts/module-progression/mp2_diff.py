"""Gate 1 for module-progression2: quiz completion and fudge (the assignment
submission's module actions), a graded topic whose assignment has its own module
item, and a teacher comment that posts a submission (recalculate). Every row each
request writes. Usage: RAILS RUST SETUP_JSON"""
import json, os, sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from grade_diff_common import run_cases
RAILS, RUST, S = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
Q = "/api/v1/courses/{course}/quizzes/{q}/submissions"
cases = [
    ("quiz complete logged out", "POST", Q + "/{qs1}/complete", lambda w: {"attempt": 1, "validation_token": w["vt1"]}, None),
    ("quiz complete as stranger", "POST", Q + "/{qs1}/complete", lambda w: {"attempt": 1, "validation_token": w["vt1"]}, "xt"),
    ("quiz complete s1 (score 0, below min_score)", "POST", Q + "/{qs1}/complete", lambda w: {"attempt": 1, "validation_token": w["vt1"]}, "st1"),
    ("quiz fudge s1 as student (refused)", "PUT", Q + "/{qs1}", {"quiz_submissions": [{"attempt": 1, "fudge_points": 5}]}, "st1"),
    ("quiz fudge s1 to 5 (meets min_score)", "PUT", Q + "/{qs1}", {"quiz_submissions": [{"attempt": 1, "fudge_points": 5}]}, "tt"),
    ("quiz fudge s1 to 1 (below again)", "PUT", Q + "/{qs1}", {"quiz_submissions": [{"attempt": 1, "fudge_points": 1}]}, "tt"),
    ("quiz complete s2", "POST", Q + "/{qs2}/complete", lambda w: {"attempt": 1, "validation_token": w["vt2"]}, "st2"),
    ("graded entry, assignment's own module item", "POST", "/api/v1/courses/{course}/discussion_topics/{dt}/entries", {"message": "mine"}, "st1"),
    ("graded entry as stranger", "POST", "/api/v1/courses/{course}/discussion_topics/{dt}/entries", {"message": "no"}, "xt"),
    ("graded entry second reply", "POST", "/api/v1/courses/{course}/discussion_topics/{dt}/entries", {"message": "again"}, "st1"),
    ("ungraded entry, first reply", "POST", "/api/v1/courses/{course}/discussion_topics/{ut}/entries", {"message": "u"}, "st1"),
    ("ungraded entry, last reply 2h ago", "POST", "/api/v1/courses/{course}/discussion_topics/{ut2}/entries", {"message": "u2"}, "st1"),
    ("comment as stranger", "PUT", "/api/v1/courses/{course}/assignments/{f}/submissions/{s1}", {"comment": {"text_comment": "x"}}, "xt"),
    ("teacher comment posts f (recalculate)", "PUT", "/api/v1/courses/{course}/assignments/{f}/submissions/{s1}", {"comment": {"text_comment": "nice"}}, "tt"),
]
# a quiz grades as `grader_id: -quiz.id`
sys.exit(0 if run_cases(cases, RAILS, RUST, S, extra_names=lambda side: {-S[side]["q"]: "-Q"}) else 1)
