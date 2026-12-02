"""Gate 1: AGS scores on an assignment's own line item (the grade writes
through submissions_grading). Usage: RAILS RUST SETUP_JSON"""
import datetime, json, sys
from gate import run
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
    ("score stranger", "POST", L + "/{li}/scores", score(userId=lambda w: w["lti_stranger"]), "tok"),
    ("score", "POST", L + "/{li}/scores", score(), "tok"),
    ("score again", "POST", L + "/{li}/scores", score(scoreGiven=9), "tok"),
    ("score fraction", "POST", L + "/{li}/scores", score(scoreGiven=7.3333, scoreMaximum=11), "tok"),
    ("score second student", "POST", L + "/{li}/scores", score(userId=lambda w: w["lti2"], scoreGiven=3, scoreMaximum=5), "tok"),
    ("score text submission", "POST", L + "/{li}/scores", score(userId=lambda w: w["lti2"], **{SUB: {"submission_type": "online_text_entry", "submission_data": "hello"}}), "tok"),
    ("score no new submission", "POST", L + "/{li}/scores", score(scoreGiven=2, **{SUB: {"new_submission": False}}), "tok"),
    ("score url submission", "POST", L + "/{li}/scores", score(scoreGiven=5, **{SUB: {"submission_type": "online_url", "submission_data": "http://example.com/x"}}), "tok"),
]
sys.exit(0 if run(cases, RAILS, RUST, S) else 1)
