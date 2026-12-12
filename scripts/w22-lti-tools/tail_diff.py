"""Gate 1 (wave 22): non-string params on the asset report, EULA and
notice handler services (fixture: lti-tail2/nrps_setup.rb).
Usage: tail_diff.py RAILS RUST SETUP_JSON"""
import json, sys, urllib.parse
from service_cases import run

RAILS, RUST, S = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
A = "/api/lti/accounts/{acctx}/external_tools"
R = "/api/lti/asset_processors/{ap}/reports"
E = "/api/lti/asset_processor_eulas/{tool}/user"
H = "/api/lti/notice-handlers/{tool}"
N = "/api/lti/courses/{course}/names_and_roles"
D = "/api/lti/asset_processor_eulas/{anon_tool}/deployment"
F = "/api/lti/accounts/{root}/feature_flags/"
def rep(**kw):
    def f(w):
        b = {"assetId": w["asset"], "type": "originality", "timestamp": "2026-12-01T10:00:00Z", "priority": 0,
             "processingProgress": "Processed", "title": "Score", "result": "12%", "visibleToOwner": True}
        b.update(kw)
        return b
    return f
def eula(**kw):
    def f(w):
        b = {"userId": w["lti0"], "timestamp": "2026-12-01T10:00:00Z", "accepted": True}
        b.update(kw)
        return b
    return f
cases = [
    ("report no token", "POST", R, rep(), None),
    ("report wrong scope", "POST", R, rep(), "eula"),
    ("report float", "POST", R, rep(type="decimal", title=0.000001, comment=-2.75), "apr"),
    ("report asset hash", "POST", R, rep(assetId={"value": "a"}), "apr"),
    ("report asset list", "POST", R, lambda w: rep(assetId=["no", w["asset"]], type="multi")(w), "apr"),
    ("missing asset", "GET", "/api/lti/asset_processors/{ap}/assets/missing", None, "apr"),
    ("eula user hash", "POST", E, eula(userId={"bad": 1}), "eula"),
    ("eula user list", "POST", E, lambda w: eula(userId=["no", w["lti0"]], timestamp="2026-11-05T10:00:00Z")(w), "eula"),
    ("pns missing tool", "GET", "/api/lti/notice-handlers/99999999", None, "pns"),
    ("pns float handler", "PUT", H, {"notice_type": "LtiContextCopyNotice", "handler": 3.5}, "pns"),
    ("pns empty list", "PUT", H, {"notice_type": "LtiContextCopyNotice", "handler": []}, "pns"),
    ("pns list handler", "PUT", H, {"notice_type": "LtiContextCopyNotice", "handler": ["abc"]}, "pns"),
    ("pns hash handler", "PUT", H, {"notice_type": "LtiContextCopyNotice", "handler": {"a": "b"}}, "pns"),
    ("pns batch overflow", "PUT", H, {"notice_type": "LtiContextCopyNotice", "handler": "http://nrps.example.com/ccn", "max_batch_size": 2147483648}, "pns"),
    ("report blank timestamp", "POST", R, rep(timestamp=""), "apr"),
    ("report null timestamp", "POST", R, rep(timestamp=None), "apr"),
    ("report false timestamp", "POST", R, rep(timestamp=False), "apr"),
    ("report int timestamp", "POST", R, rep(timestamp=5), "apr"),
    ("report list timestamp", "POST", R, rep(timestamp=["a"]), "apr"),
    ("report hash timestamp", "POST", R, rep(timestamp={"a": 1}), "apr"),
    ("report local timestamp", "POST", R, rep(timestamp="2026-12-01T09:00:00"), "apr"),
    ("report basic timestamp", "POST", R, rep(timestamp="20261201T083000-0500", type="basic"), "apr"),
    ("report date-only timestamp", "POST", R, rep(timestamp="2026-12-01", type="dateonly"), "apr"),
    ("report title list", "POST", R, rep(type="t-list", title=["x"]), "apr"),
    ("report title true", "POST", R, rep(type="t-bool", title=True, comment=False), "apr"),
    ("report int priority string type", "POST", R, rep(type=7, priority="2"), "apr"),
    ("report assetId int", "POST", R, rep(assetId=5), "apr"),
    ("report assetId true", "POST", R, rep(assetId=True), "apr"),
    ("report assetId blank", "POST", R, rep(assetId=""), "apr"),
    ("report type hash", "POST", R, rep(type={"a": 1}), "apr"),
    ("eula int timestamp", "POST", E, eula(timestamp=7), "eula"),
    ("eula false timestamp", "POST", E, eula(timestamp=False), "eula"),
    ("eula blank userId", "POST", E, eula(userId=""), "eula"),
    ("eula int userId", "POST", E, eula(userId=12), "eula"),
    ("eula true userId", "POST", E, eula(userId=True), "eula"),
    ("eula accepted false", "POST", E, eula(accepted=False, timestamp="2026-12-03T10:00:00Z"), "eula"),
    ("eula accepted missing", "POST", E, lambda w: {"userId": w["lti0"], "timestamp": "2026-12-04T10:00:00Z"}, "eula"),
    ("eula local timestamp", "POST", E, eula(timestamp="2026-12-05T10:00:00"), "eula"),
    ("pns int type", "PUT", H, {"notice_type": 5, "handler": ""}, "pns"),
    ("pns blank type", "PUT", H, {"notice_type": "", "handler": ""}, "pns"),
    ("pns null handler", "PUT", H, {"notice_type": "LtiContextCopyNotice", "handler": None}, "pns"),
    ("pns false handler", "PUT", H, {"notice_type": "LtiContextCopyNotice", "handler": False}, "pns"),
    ("pns true handler", "PUT", H, {"notice_type": "LtiContextCopyNotice", "handler": True}, "pns"),
    ("pns int handler", "PUT", H, {"notice_type": "LtiContextCopyNotice", "handler": 5}, "pns"),
    ("pns index", "GET", H, None, "pns"),
    ("report form", "POST", R,
     lambda w: urllib.parse.urlencode(rep(type="form", **{"https://example.org/x": "v"})(w)).encode(),
     "apr", "application/x-www-form-urlencoded"),
    ("progress course", "GET", "/api/lti/courses/{course}/progress/{p_course}", None, "prog"),
    ("progress assignment", "GET", "/api/lti/courses/{course}/progress/{p_done}", None, "prog"),
    ("progress no token", "GET", "/api/lti/courses/{course}/progress/{p_done}", None, None),
    ("progress wrong scope", "GET", "/api/lti/courses/{course}/progress/{p_done}", None, "tok"),
    ("flags virtual", "GET", F + "moderated_grading", None, "look"),
    ("flags explicit", "GET", F + "lti_asset_processor", None, "look"),
    ("flags no scope", "GET", F + "moderated_grading", None, "tok"),
    ("members malformed", "GET", N, None, "bad.bad.bad"),
    ("members invalid jwt", "GET", N, None, "e30.e30.e30"),
    ("members invalid alg", "GET", N, None, "eyJhbGciOiJub25lIn0.e30.e30"),
    ("members future", "GET", N, None, "future"),
    ("members missing token", "GET", N, None, None),
    ("members course rlid", "GET", "/api/lti/courses/{course}/names_and_roles?rlid={ctx}", None, "tok"),
    ("members anonymous", "GET", "/api/lti/courses/{course}/names_and_roles?rlid={ctx}", None, "anon"),
    ("members assignment", "GET", "/api/lti/courses/{course}/names_and_roles?rlid={rl}", None, "tok"),
    ("members other tool", "GET", "/api/lti/courses/{course}/names_and_roles?rlid={rl}", None, "anon"),
    ("members learner", "GET", "/api/lti/courses/{course}/names_and_roles?rlid={rl}&role=http%3A%2F%2Fpurl.imsglobal.org%2Fvocab%2Flis%2Fv2%2Fmembership%23Learner&limit=1", None, "tok"),
    ("members group", "GET", "/api/lti/groups/{group}/names_and_roles?rlid={ctx}", None, "tok"),
    ("members group assignment", "GET", "/api/lti/groups/{group}/names_and_roles?rlid={rl}", None, "tok"),
    ("members group invalid", "GET", "/api/lti/groups/{group}/names_and_roles?rlid=bad", None, "tok"),
    ("members invalid rlid", "GET", "/api/lti/courses/{course}/names_and_roles?rlid=bad", None, "tok"),
    ("install no token", "POST", A, {}, None),
    ("install wrong scope", "POST", A, {}, "tok"),
    ("account tools", "GET", A, None, "aet"),
    ("install missing client", "POST", A, {}, "aet"),
    ("install unknown", "POST", A, {"client_id": "99999999"}, "aet"),
    ("install plain", "POST", A, lambda w: {"client_id": str(w["dk_plain"])}, "aet"),
    ("install unique", "POST", A, lambda w: {"client_id": str(w["dk"]), "verify_uniqueness": True}, "aet"),
    ("install", "POST", A, lambda w: {"client_id": str(w["dk"])}, "aet"),
    ("eula deployment missing", "PUT", D, {}, "deployment"),
    ("eula deployment scope", "PUT", D, {"eulaRequired": False}, "eula"),
    ("eula deployment no token", "PUT", D, {"eulaRequired": True}, None),
    ("eula deployment", "PUT", D, {"eulaRequired": True}, "deployment"),
    ("delete tool missing token", "DELETE", A + "/{anon_tool}", None, None),
    ("delete tool wrong scope", "DELETE", A + "/{anon_tool}", None, "tok"),
    ("delete tool missing", "DELETE", A + "/99999999", None, "aet"),
    ("delete tool", "DELETE", A + "/{anon_tool}", None, "aet"),
    ("progress after install", "GET", "/api/lti/courses/{course}/progress/{p_done}", None, "prog"),
]
run(cases, RAILS, RUST, S)
