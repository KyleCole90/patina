"""Check LTI 2 service permission, version history and attachment scoping."""
import json, sys
from service_cases import run

path = "/api/lti/assignments/{aid}/submissions/{sid}"
sub = "/api/lti/subscriptions"
course = "/api/lti/courses/{cid}"
cases = [
    ("originality bad time", "POST", "/api/lti/assignments/{other_aid}/submissions/{upload}/originality_report",
     {"originality_report": {"attempt":1, "originality_score": 22.5}}, "jwt_ok"),
    ("originality attempt", "POST", path + "/originality_report",
     {"originality_report": {"attempt":1, "originality_score": 22.5}}, "jwt_ok"),
    ("course missing", "POST", "/api/lti/courses/0/authorize", {}, None),
    ("course no grant", "POST", course+"/authorize", {}, None),
    ("course bad grant", "POST", course+"/authorize",
     {"grant_type":"urn:ietf:params:oauth:grant-type:jwt-bearer", "assertion":"invalid"}, None),
    ("course proxy logged out", "POST", course+"/tool_proxy", {}, None),
    ("course proxy bad bearer", "POST", course+"/tool_proxy", {}, "invalid"),
    ("course proxy no registration", "POST", course+"/tool_proxy", {}, "jwt_ok"),
    ("submission logged out", "GET", path, None, None),
    ("submission wrong proxy", "GET", path, None, "jwt_bad"),
    ("submission missing", "GET", path.replace("{sid}", "0"), None, "jwt_ok"),
    ("submission show", "GET", path, None, "jwt_ok"),
    ("submission file", "GET", path.replace("{sid}", "{upload}"), None, "jwt_ok"),
    ("submission history", "GET", path+"/history", None, "jwt_ok"),
    ("history logged out", "GET", path+"/history", None, None),
    ("unrelated file", "GET", path+"/attachment/{file}", None, "jwt_ok"),
    ("missing file", "GET", path+"/attachment/0", None, "jwt_ok"),
    ("file logged out", "GET", path+"/attachment/{file}", None, None),
    ("subscriptions", "GET", sub, None, "jwt_ok"),
    ("subscriptions no token", "GET", sub, None, None),
    ("subscription create", "POST", sub, {}, "jwt_ok"),
    ("subscription destroy", "DELETE", sub+"/x", None, "jwt_ok"),
]
run(cases, sys.argv[1], sys.argv[2], {"rails": json.loads(sys.argv[3])})
