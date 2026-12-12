"""Gate 1 (wave 22): AGS score params of other types, iso8601
timestamps, and line item extensions that aren't a hash.
Usage: ags_diff.py RAILS RUST SETUP_JSON (CANVAS_DB=canvas_test_$SLOT)"""
import json, sys
from service_cases import run

RAILS, RUST, S = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
W = S["rails"]
L = "/api/lti/courses/{course}/line_items"
EXT = "https://canvas.instructure.com/lti/submission"
TYPE = "https://canvas.instructure.com/lti/submission_type"
def base(user_key, sec, **kw):
    b = {
        "userId": W[user_key],
        "activityProgress": "Completed",
        "gradingProgress": "FullyGraded",
        "timestamp": f"2026-12-02T12:00:{sec:02d}.000Z",
    }
    b.update(kw)
    return b

def line(**kw):
    return {"label": "Test", "scoreMaximum": 5, **kw}

cases = [
    ("horizon create", "POST", L.replace("{course}","{horizon}"), line(), "tok"),
    ("grading period create", "POST", L.replace("{course}","{quarterly}"), line(endDateTime="2026-12-20T22:00:00Z"), "tok"),
    ("linked create", "POST", L, line(resourceLinkId=W["rl"]), "tok"),
    ("linked create bad id", "POST", L, line(resourceLinkId="bogus"), "tok"),
    ("linked create no label", "POST", L, line(resourceLinkId=W["rl"], label=None), "tok"),
    ("extension not graded", "POST", L, line(**{TYPE: {"type":"not_graded"}}), "tok"),
    ("extension wiki", "POST", L, line(**{TYPE: {"type":"wiki_page"}}), "tok"),
    ("extension peer", "POST", L, line(**{TYPE: {"type":"peer_review"}}), "tok"),
    ("extension external empty", "POST", L, line(**{TYPE: {"type":"external_tool"}}), "tok"),
    ("extension external url", "POST", L, line(**{TYPE: {"type":"external_tool", "external_tool_url":"https://tools.example.org/launch"}}), "tok"),
    ("extension external matching", "POST", L, line(**{TYPE: {"type":"external_tool", "external_tool_url":W["url"]}}), "tok"),
    ("update mapped invalid points", "PUT", L+"/{made2}", {"scoreMaximum":-10}, "tok"),
    ("update mapped invalid title", "PUT", L+"/{made2}", {"scoreMaximum":4, "label":"q"*257}, "tok"),
    ("update mapped invalid dates", "PUT", L+"/{made2}", {"startDateTime":"2027-01-01T00:00:00Z","endDateTime":"2026-01-01T00:00:00Z"}, "tok"),
    ("update mapped reset", "PUT", L+"/{made2}", {"startDateTime":None,"endDateTime":None, "label":"made2"}, "tok"),
    ("update mapped title", "PUT", L+"/{made2}", {"label":"New label"}, "tok"),
    ("update mapped points", "PUT", L+"/{made2}", {"scoreMaximum":15}, "tok"),
    ("update mapped dates", "PUT", L+"/{made2}", {"startDateTime":"2026-12-01T00:00:00Z","endDateTime":"2026-12-21T23:59:00Z"}, "tok"),
    ("update mapped linked", "PUT", L+"/{li}", {"label":"New linked label"}, "tok"),
    ("extension scalar", "POST", L, line(**{TYPE: "invalid"}), "tok"),
    ("extension empty", "POST", L, line(**{TYPE: {}}), "tok"),
    ("extension invalid", "POST", L, line(**{TYPE: {"type":"mystery"}}), "tok"),
    ("extension type none", "POST", L, line(**{TYPE: {"type":"none"}}), "tok"),
    ("extension on paper", "POST", L, line(**{TYPE: {"type":"on_paper"}}), "tok"),
    ("extension update", "PUT", L+"/{made2}", {TYPE: {"type":"none"}}, "tok"),
    ("show no resource link", "GET", L+"/{extra}?resourceLinkId=bogus", None, "tok"),
    ("results no resource link", "GET", L+"/{extra}/results?resourceLinkId=bogus", None, "tok"),
    ("create score overflow", "POST", L, line(scoreMaximum="1e500"), "tok"),
    ("create score hex", "POST", L, line(scoreMaximum="0x1e"), "tok"),
    ("create score underscore", "POST", L, line(scoreMaximum="1_000"), "tok"),
    ("wrong scope", "POST", L + "/{li}/scores", base("us2", 1), "ro"),
    ("result extension invalid", "GET", L + "/{extra}/results", None, "tok"),
    ("index extension invalid", "GET", L, None, "tok"),
    ("filter list", "GET", L + "?tag[]=absent&tag[]=abc", None, "tok"),
    ("filter hash", "GET", L + "?tag[bad]=x", None, "tok"),
    ("score with absent link", "POST", L + "/{extra}/scores", base("us2", 1, resourceLinkId="other"), "tok"),
    ("update with absent link", "PUT", L + "/{extra}", {"resourceLinkId": "other"}, "tok"),
    ("score list user", "POST", L + "/{li}/scores", base("us2", 1, userId=[1]), "tok"),
    ("score boolean user", "POST", L + "/{li}/scores", base("us2", 1, userId=True), "tok"),
    ("score float user", "POST", L + "/{li}/scores", base("us2", 1, userId=1.6), "tok"),
    ("score boolean", "POST", L + "/{li}/scores", base("us2", 1, scoreGiven=True, scoreMaximum=10), "tok"),
    ("score hash", "POST", L + "/{li}/scores", base("us2", 1, scoreGiven=1, scoreMaximum={"a": 2}), "tok"),
    ("score extension list", "POST", L + "/{li}/scores", base("us2", 1, **{EXT: [{"new_submission": True}]}), "tok"),
    ("create bad score", "POST", L, {"scoreMaximum":"1..2","label":"Test"}, "tok"),
    ("create bool score", "POST", L, {"scoreMaximum":False,"label":"Test"}, "tok"),
    ("create list score", "POST", L, {"scoreMaximum":[2],"label":"Test"}, "tok"),
    ("create numeric tag", "POST", L, {"tag":23,"label":True,"scoreMaximum":"1e2"}, "tok"),
    ("create list label", "POST", L, {"scoreMaximum":1,"label":[1]}, "tok"),
    ("blank activityProgress", "POST", L + "/{li}/scores", base("us2", 1, activityProgress=""), "tok"),
    ("false timestamp", "POST", L + "/{li}/scores", base("us2", 1, timestamp=False), "tok"),
    ("blank timestamp", "POST", L + "/{li}/scores", base("us2", 1, timestamp=""), "tok"),
    ("int timestamp", "POST", L + "/{li}/scores", base("us2", 1, timestamp=5), "tok"),
    ("list timestamp", "POST", L + "/{li}/scores", base("us2", 1, timestamp=["x"]), "tok"),
    ("unparseable timestamp", "POST", L + "/{li}/scores", base("us2", 1, timestamp="soonish"), "tok"),
    ("submission string", "POST", L + "/{li}/scores", base("us2", 2, submission="x"), "tok"),
    ("submission list", "POST", L + "/{li}/scores", base("us2", 2, submission=["x"]), "tok"),
    ("submission int", "POST", L + "/{li}/scores", base("us2", 2, submission=3), "tok"),
    ("extension string", "POST", L + "/{li}/scores", base("us2", 2, **{EXT: "x"}), "tok"),
    ("extension submitted_at int", "POST", L + "/{li}/scores", base("us2", 2, **{EXT: {"submitted_at": 5}}), "tok"),
    ("submittedAt false then ext", "POST", L + "/{li}/scores",
     base("us2", 3, submission={"submittedAt": False}, **{EXT: {"submitted_at": "2026-12-01T11:55:00Z"}}), "tok"),
    ("submittedAt local", "POST", L + "/{li}/scores", base("us2", 4, submission={"submittedAt": "2026-12-01T11:00:00"}), "tok"),
    ("local timestamp", "POST", L + "/{li}/scores", base("us", 5, timestamp="2026-12-02T12:30:00", scoreGiven=4, scoreMaximum=10), "tok"),
    ("basic timestamp", "POST", L + "/{li}/scores", base("us", 6, timestamp="20261202T130000Z", scoreGiven=5, scoreMaximum=10), "tok"),
    ("older timestamp", "POST", L + "/{li}/scores", base("us", 7, timestamp="2026-12-01T00:00:00Z"), "tok"),
    ("no token", "POST", L + "/{li}/scores", base("us2", 9, timestamp=5), None),
    ("results extra (string extensions)", "GET", L + "/{extra}/results", None, "tok"),
    ("line item extra", "GET", L + "/{extra}", None, "tok"),
    ("update made label", "PUT", L + "/{made2}", {"label": "renamed", "scoreMaximum": 6}, "tok"),
    ("update made tag only", "PUT", L + "/{made2}", {"tag": "tg"}, "tok"),
    ("destroy made", "DELETE", L + "/{made}", None, "tok"),
    ("show made after", "GET", L + "/{made}", None, "tok"),
    ("score comment list", "POST", L+"/{li}/scores", base("us2", 31, comment=["hello"]), "tok"),
    ("score type number", "POST", L+"/{li}/scores", base("us2", 32, **{EXT:{"submission_type":12}}), "tok"),
    ("score type unknown", "POST", L+"/{li}/scores", base("us2", 33, **{EXT:{"submission_type":"bad"}}), "tok"),
    ("score reset list", "POST", L+"/{li}/scores", base("us2", 34, gradingProgress="Pending", scoreGiven=["hello"]), "tok"),
    ("score reset true", "POST", L+"/{li}/scores", base("us2", 35, gradingProgress="Pending", scoreGiven=True), "tok"),
    ("score data number", "POST", L+"/{li}/scores", base("us2", 36, **{EXT:{"submission_type":"online_url", "submission_data":3}}), "tok"),
    ("score text comment", "POST", L+"/{li}/scores", base("us2", 37, scoreGiven=4, scoreMaximum=10, comment="  good work!  "), "tok"),
    ("score preserve comment", "POST", L+"/{li}/scores", base("us2", 38, comment="saved", **{EXT:{"preserve_score":True}}), "tok"),
    ("score empty comment", "POST", L+"/{li}/scores", base("us2", 39, comment="    "), "tok"),
    ("score transitional", "POST", L+"/{transitional}/scores", base("us", 41, scoreGiven=4, scoreMaximum=10), "tok"),
    ("score deleted result", "POST", L+"/{removed}/scores", base("us", 42, scoreGiven=4, scoreMaximum=10), "tok"),
    ("score existing human", "POST", L+"/{human}/scores", base("us", 43, scoreGiven=4, scoreMaximum=10), "tok"),
    ("score missing file url", "POST", L+"/{missing_file}/scores", base("us", 44, **{EXT: {"content_items":[{"type":"file","title":"file.txt"}]}}), "tok"),
    ("score missing file", "POST", L+"/{missing_file}/scores", base("us", 45, **{EXT: {"content_items":[{"type":"file"}]}}), "tok"),
    ("index after", "GET", L, None, "tok"),
]

run(cases, RAILS, RUST, S)
