"""Gate 1 (wave 22): non-string params on the asset report, EULA and
notice handler services (fixture: lti-tail2/nrps_setup.rb).
Usage: tail_diff.py RAILS RUST SETUP_JSON"""
import json, os, sys
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "lti-tail2"))
import re
import gate
from gate import run

# the Mime::Type's `hash` is per Ruby process (Rust writes 0)
_namer = gate.namer
def namer(w):
    ints, text = _namer(w)
    ap = w.get("ap")
    def text2(t):
        t = re.sub(r"(?m)^(\s*hash: )-?\d+$", r"\1HASH", text(t))
        # the asset processor's id is under 100 on a fresh DB, which `namer` skips
        t = re.sub(rf"(?<=asset_processors/){ap}(?=/)|(?<=asset_processor_id: \"){ap}(?=\")", "AP", t)
        # the tool and its key, also under 100, where each appears
        tool, dk = w.get("tool"), w.get("dk")
        t = re.sub(rf"(?<=asset_processor_eulas/){tool}(?=/)|(?<=notice-handlers/){tool}\b|(?<=context_external_tool_id: \"){tool}(?=\")|(?<=\"deployment_id\":\"){tool}(?=:)", "TOOL", t)
        return re.sub(rf"(?<=\bdk=){dk}(?=;)|(?<=\"client_id\":){dk}\b", "DK", t)
    return ints, text2
gate.namer = namer
RAILS, RUST, S = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
R = "/api/lti/asset_processors/{ap}/reports"
E = "/api/lti/asset_processor_eulas/{tool}/user"
H = "/api/lti/notice-handlers/{tool}"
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
]
sys.exit(0 if run(cases, RAILS, RUST, S) else 1)
