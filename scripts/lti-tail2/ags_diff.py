"""Gate 1: AGS writes (line item create/update/destroy, scores) and the
results user_id filter. Usage: RAILS RUST SETUP_JSON"""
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
    # line item create
    ("create no token", "POST", L, {"scoreMaximum": 1, "label": "x"}, None),
    ("create read-only scope", "POST", L, {"scoreMaximum": 1, "label": "x"}, "ro"),
    ("create other account key", "POST", L, {"scoreMaximum": 1, "label": "x"}, "acct"),
    ("create expired token", "POST", L, {"scoreMaximum": 1, "label": "x"}, "expired"),
    ("create", "POST", L, {"scoreMaximum": 10, "label": "new li", "tag": "tg", "resourceId": "rid"}, "tok"),
    ("create dates", "POST", L, {"scoreMaximum": 4.5, "label": "dated", "startDateTime": "2026-12-01T10:00:00Z",
                                 "endDateTime": "2027-01-15T18:30:00Z"}, "tok"),
    # 23:59 in Auckland and 05:59 in Denver: `infer_all_day` reads Time.zone
    ("create end at a zone's 23:59", "POST", L, {"scoreMaximum": 2, "label": "all day?", "endDateTime": "2027-01-15T10:59:00Z"}, "tok"),
    ("create end at UTC 23:59", "POST", L, {"scoreMaximum": 2, "label": "utc all day", "endDateTime": "2027-01-15T23:59:00Z"}, "tok"),
    ("create with resourceLinkId", "POST", L, lambda w: {"scoreMaximum": 3, "label": "on link", "resourceLinkId": w["rl"]}, "tok"),
    ("index gibberish token", "GET", L, None, "gibberish"),
    ("index wrong aud token", "GET", L, None, "aud"),
    ("index bad signature token", "GET", L, None, "badsig"),
    # line item update
    ("update read-only scope", "PUT", L + "/{extra}", {"label": "nope"}, "ro"),
    ("update extra", "PUT", L + "/{extra}", {"label": "renamed", "scoreMaximum": 6, "tag": "t2"}, "tok"),
    ("update assignment item tag only", "PUT", L + "/{li}", {"tag": "only tag"}, "tok"),
    ("update assignment item", "PUT", L + "/{li}", {"label": "renamed asg", "scoreMaximum": 12}, "tok"),
    ("update other course", "PUT", "/api/lti/courses/{course}/line_items/999999999", {"label": "x"}, "tok"),
    # line item destroy
    ("destroy coupled", "DELETE", L + "/{li}", None, "tok"),
    ("destroy extra", "DELETE", L + "/{extra}", None, "tok"),
    ("destroy extra again", "DELETE", L + "/{extra}", None, "tok"),
    # scores
    ("score read-only scope", "POST", L + "/{li}/scores", score(), "ro"),
    ("score stale timestamp", "POST", L + "/{li}/scores", score(timestamp="2020-01-01T00:00:00Z"), "tok"),
    ("score missing params", "POST", L + "/{li}/scores", score(activityProgress=None), "tok"),
    ("score stranger", "POST", L + "/{li}/scores", score(userId=lambda w: w["lti_stranger"]), "tok"),
    ("score unpublished", "POST", L + "/{unli}/scores", score(), "tok"),
    ("score negative max", "POST", L + "/{li}/scores", score(scoreMaximum=-1), "tok"),
    ("score", "POST", L + "/{li}/scores", score(), "tok"),
    ("score with comment, second student", "POST", L + "/{li}/scores", score(userId=lambda w: w["lti2"], scoreGiven=3, scoreMaximum=5, comment="ok"), "tok"),
    ("score again", "POST", L + "/{li}/scores", score(scoreGiven=9), "tok"),
    ("score pending (reset)", "POST", L + "/{li}/scores", score(gradingProgress="Pending", activityProgress="InProgress"), "tok"),
    ("score text submission", "POST", L + "/{li}/scores", score(**{SUB: {"submission_type": "online_text_entry", "submission_data": "hello"}}), "tok"),
    ("score no new submission", "POST", L + "/{li}/scores", score(scoreGiven=2, **{SUB: {"new_submission": False}}), "tok"),
    ("score extra line item", "POST", L + "/{extra}/scores", score(scoreGiven=4, scoreMaximum=5), "tok"),
    # results user filter
    ("results by user_id", "GET", L + "/{li}/results?user_id={lti}", None, "tok"),
    ("results by canvas user id", "GET", L + "/{li}/results?user_id={us}", None, "tok"),
    ("results by stranger", "GET", L + "/{li}/results?user_id={lti_stranger}", None, "tok"),
]
sys.exit(0 if run(cases, RAILS, RUST, S) else 1)
