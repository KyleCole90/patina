"""Gate 1: LTI AGS progress show (fixture: nrps_setup.rb). Usage: RAILS RUST SETUP_JSON"""
import json, sys
from gate import run
RAILS, RUST, S = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
P = "/api/lti/courses/{course}/progress/"
cases = [
    ("no token", "GET", P + "{p_run}", None, None),
    ("expired token", "GET", P + "{p_run}", None, "expired"),
    ("NRPS-only scope", "GET", P + "{p_run}", None, "tok"),
    ("other account key", "GET", P + "{p_run}", None, "acct"),
    ("running", "GET", P + "{p_run}", None, "prog"),
    ("completed with results", "GET", P + "{p_done}", None, "prog"),
    ("another tool's assignment", "GET", P + "{p_anon}", None, "prog"),
    ("assignment without a tool", "GET", P + "{p_plain}", None, "prog"),
    ("course progress", "GET", P + "{p_course}", None, "prog"),
    ("missing progress", "GET", P + "999999999", None, "prog"),
]
sys.exit(0 if run(cases, RAILS, RUST, S) else 1)
