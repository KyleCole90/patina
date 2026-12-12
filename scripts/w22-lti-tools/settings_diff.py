"""Tool setting updates using the grading-lti proxy fixtures."""
import json, sys
from service_cases import run

full = "application/vnd.ims.lti.v2.toolsettings+json"
simple = "application/vnd.ims.lti.v2.toolsettings.simple+json"
path = "/api/lti/tool_settings/{upd_id}.json"
cases = [
    ("settings no token", "PUT", path, {}, None, simple),
    ("settings disabled", "PUT", path, {}, "disabled_jwt", simple),
    ("settings empty", "PUT", path, b"", "bearer_jwt", full),
    ("settings invalid JSON", "PUT", path, b"{", "bearer_jwt", full),
    ("settings graph missing", "PUT", path, {}, "bearer_jwt", full),
    ("settings graph empty", "PUT", path, {"@graph": []}, "bearer_jwt", full),
    ("settings graph mismatch", "PUT", path, {"@graph": [{"@type": "Other"}]}, "bearer_jwt", full),
    ("settings graph valid", "PUT", path, {"@graph": [{"@type": "LtiLink", "custom": {"x": 5}}]}, "bearer_jwt", full),
    ("settings simple", "PUT", path, {"y": 1.25, "a": [1, 2]}, "bearer_jwt", simple),
]
run(cases, sys.argv[1], sys.argv[2], {"rails": json.loads(sys.argv[3])})
