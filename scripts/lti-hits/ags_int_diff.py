"""Gate 1: AGS scores with a JSON integer userId (fixture: lti-tail2's
ags_setup.rb). Usage: RAILS RUST SETUP_JSON  (CANVAS_DB=canvas_test_$SLOT)"""
import datetime, json, os, sys
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "lti-tail2"))
from gate import run

RAILS, RUST, S = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
L = "/api/lti/courses/{course}/line_items"
now = lambda: datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.%f")[:-3] + "Z"


def score(user, **kw):
    def f(w):
        b = {"userId": user(w), "activityProgress": "Completed", "gradingProgress": "FullyGraded", "timestamp": now(),
             "scoreGiven": 7, "scoreMaximum": 10}
        b.update(kw)
        return b
    return f


cases = [
    ("integer canvas user id", "POST", L + "/{li}/scores", score(lambda w: int(w["us"])), "tok"),
    ("integer canvas user id again", "POST", L + "/{li}/scores", score(lambda w: int(w["us"]), scoreGiven=6), "tok"),
    ("integer unknown user", "POST", L + "/{li}/scores", score(lambda w: 999999999), "tok"),
    ("negative integer user", "POST", L + "/{li}/scores", score(lambda w: -3), "tok"),
    ("float user", "POST", L + "/{li}/scores", score(lambda w: 1.5), "tok"),
    ("integer user_id param", "POST", L + "/{li}/scores", lambda w: {k: v for k, v in score(lambda w: int(w["us"]))(w).items() if k != "userId"} | {"user_id": int(w["us"])}, "tok"),
]
sys.exit(0 if run(cases, RAILS, RUST, S) else 1)
