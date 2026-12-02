"""Gate 1: the tool consumer profile with lti2_rereg on offers
ToolProxyUpdateRequest. Usage: RAILS RUST SETUP_JSON"""
import json, sys
from gate import run
RAILS, RUST, S = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
cases = [
    ("profile, lti2_rereg on", "GET", "/api/lti/accounts/{root}/tool_consumer_profile", None, None),
]
sys.exit(0 if run(cases, RAILS, RUST, S) else 1)
