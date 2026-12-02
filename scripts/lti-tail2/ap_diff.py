"""Gate 1: LTI asset processor reports and asset downloads (fixture:
nrps_setup.rb). Usage: RAILS RUST SETUP_JSON"""
import json, sys
from gate import run
RAILS, RUST, S = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
R = "/api/lti/asset_processors/{ap}/reports"
def rep(**kw):
    def f(w):
        b = {"assetId": w["asset"], "type": "originality", "timestamp": "2026-12-01T10:00:00Z", "priority": 0,
             "processingProgress": "Processed", "title": "Score", "result": "12%", "visibleToOwner": True}
        b.update(kw)
        return {k: v for k, v in b.items() if v is not None}
    return f
cases = [
    ("report no token", "POST", R, rep(), None),
    ("report read scope only", "POST", R, rep(), "tok"),
    ("report another key", "POST", R, rep(), "apr_anon"),
    ("report missing processor", "POST", "/api/lti/asset_processors/999999999/reports", rep(), "apr"),
    ("report other assignment's asset", "POST", R, lambda w: rep()(w) | {"assetId": w["asset_b"]}, "apr"),
    ("report bad timestamp", "POST", R, rep(timestamp="soon"), "apr"),
    ("report numeric type", "POST", R, rep(type=5), "apr"),
    ("report", "POST", R, rep(**{"https://example.com/ext": {"a": 1}, "ignored": 2}), "apr"),
    ("report older", "POST", R, rep(timestamp="2026-11-01T10:00:00Z"), "apr"),
    ("report newer replaces", "POST", R, rep(timestamp="2026-12-02T10:00:00Z", processingProgress="Failed", errorCode="DOWNLOAD_FAILED", indicationColor="#00FF00", indicationAlt="ok", comment="c", priority=3, visibleToOwner=False), "apr"),
    ("report second type", "POST", R, rep(type="other"), "apr"),
    ("report bad color", "POST", R, rep(type="t3", indicationColor="green"), "apr"),
    ("asset no token", "GET", "/api/lti/asset_processors/{ap}/assets/{asset}", None, None),
    ("asset wrong scope", "GET", "/api/lti/asset_processors/{ap}/assets/{asset}", None, "eula"),
    ("asset text entry", "GET", "/api/lti/asset_processors/{ap}/assets/{asset}", None, "apr"),
    ("asset other assignment", "GET", "/api/lti/asset_processors/{ap}/assets/{asset_b}", None, "apr"),
    ("asset older attempt", "GET", "/api/lti/asset_processors/{ap}/assets/{asset_old}", None, "apr"),
]
sys.exit(0 if run(cases, RAILS, RUST, S) else 1)
