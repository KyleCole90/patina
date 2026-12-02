"""Gate 1: LTI asset processor EULA acceptances (fixture: nrps_setup.rb).
Usage: RAILS RUST SETUP_JSON"""
import json, sys
from gate import run
RAILS, RUST, S = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
E = "/api/lti/asset_processor_eulas/{tool}/user"
acc = lambda ts, ok=True, who="lti0": (lambda w: {"userId": w[who], "timestamp": ts, "accepted": ok})
cases = [
    ("no token", "POST", E, acc("2026-12-01T10:00:00Z"), None),
    ("NRPS-only scope", "POST", E, acc("2026-12-01T10:00:00Z"), "tok"),
    ("another key's tool", "POST", E, acc("2026-12-01T10:00:00Z"), "eula_anon"),
    ("missing tool", "POST", "/api/lti/asset_processor_eulas/999999999/user", acc("2026-12-01T10:00:00Z"), "eula"),
    ("unknown user", "POST", E, lambda w: {"userId": "nope", "timestamp": "2026-12-01T10:00:00Z", "accepted": True}, "eula"),
    ("bad timestamp", "POST", E, acc("yesterday"), "eula"),
    ("accept", "POST", E, acc("2026-12-01T10:00:00Z"), "eula"),
    ("older timestamp", "POST", E, acc("2026-11-01T10:00:00Z", False), "eula"),
    ("same timestamp", "POST", E, acc("2026-12-01T10:00:00Z", False), "eula"),
    ("newer, declined", "POST", E, acc("2026-12-02T08:30:00.250+02:00", False), "eula"),
    ("second user", "POST", E, acc("2026-12-01T10:00:00Z", who="lti1"), "eula"),
    ("delete no token", "DELETE", E, None, None),
    ("delete", "DELETE", E, None, "eula"),
    ("accept after delete", "POST", E, acc("2026-11-01T10:00:00Z"), "eula"),
]
sys.exit(0 if run(cases, RAILS, RUST, S) else 1)
