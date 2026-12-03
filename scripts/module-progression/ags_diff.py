"""Gate 1: AGS scores on a tool assignment in a module (min_score 5): the score
write runs the assignment's module actions inline. Usage: RAILS RUST SETUP_JSON"""
import datetime, json, os, sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from grade_diff_common import run_cases
RAILS, RUST, S = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
L = "/api/lti/courses/{course}/line_items"
now = lambda: datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.%f")[:-3] + "Z"
def score(**kw):
    def f(w):
        b = {"userId": w["lti"], "activityProgress": "Completed", "gradingProgress": "FullyGraded", "timestamp": now(),
             "scoreGiven": 8, "scoreMaximum": 10}
        b.update({k: (v(w) if callable(v) else v) for k, v in kw.items()})
        return {k: v for k, v in b.items() if v is not None}
    return f
SUB = "https://canvas.instructure.com/lti/submission"
cases = [
    ("warm up (lazy default rows)", "POST", L + "/{li}/scores", score(userId=lambda w: w["lti_stranger"]), "tok"),
    ("score no token", "POST", L + "/{li}/scores", score(), None),
    ("score read-only scope", "POST", L + "/{li}/scores", score(), "ro"),
    ("score below min_score", "POST", L + "/{li}/scores", score(scoreGiven=3), "tok"),
    ("score meets min_score", "POST", L + "/{li}/scores", score(scoreGiven=8), "tok"),
    ("score again", "POST", L + "/{li}/scores", score(scoreGiven=9), "tok"),
    ("score back below", "POST", L + "/{li}/scores", score(scoreGiven=2), "tok"),
    ("score second student, text submission", "POST", L + "/{li}/scores",
     score(userId=lambda w: w["lti2"], scoreGiven=6, **{SUB: {"submission_type": "online_text_entry", "submission_data": "hi"}}), "tok"),
]
sys.exit(0 if run_cases(cases, RAILS, RUST, S) else 1)
