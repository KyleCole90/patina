"""Gate 1 (wave 21 Batch 2A): EULA deployment PUT, course tool_consumer_profile,
group names_and_roles, account_external_tools POST/DELETE.
Usage: batch2a_diff.py RAILS RUST SETUP_JSON (CANVAS_DB=canvas_test_$SLOT)"""
import json, os, sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "lti-tail2"))
from gate import run

RAILS, RUST, S = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])

cases = [
    # 1. PUT /api/lti/asset_processor_eulas/:tool_id/deployment
    ("eula dep no token", "PUT", "/api/lti/asset_processor_eulas/{tool}/deployment", {"eulaRequired": True}, None),
    ("eula dep wrong scope", "PUT", "/api/lti/asset_processor_eulas/{tool}/deployment", {"eulaRequired": True}, "nrps"),
    ("eula dep other key", "PUT", "/api/lti/asset_processor_eulas/{tool}/deployment", {"eulaRequired": True}, "eula_anon"),
    ("eula dep missing tool", "PUT", "/api/lti/asset_processor_eulas/999999999/deployment", {"eulaRequired": True}, "eula"),
    ("eula dep missing param", "PUT", "/api/lti/asset_processor_eulas/{tool}/deployment", {}, "eula"),
    ("eula dep enable", "PUT", "/api/lti/asset_processor_eulas/{tool}/deployment", {"eulaRequired": True}, "eula"),
    ("eula dep disable", "PUT", "/api/lti/asset_processor_eulas/{tool}/deployment", {"eulaRequired": False}, "eula"),
    # 2. GET /api/lti/groups/:group_id/names_and_roles
    ("group nrps no token", "GET", "/api/lti/groups/{group}/names_and_roles", None, None),
    ("group nrps wrong scope", "GET", "/api/lti/groups/{group}/names_and_roles", None, "eula"),
    ("group nrps public", "GET", "/api/lti/groups/{group}/names_and_roles", None, "nrps"),
    ("group nrps anon", "GET", "/api/lti/groups/{group}/names_and_roles", None, "nrps_anon"),
    ("group nrps role Manager", "GET", "/api/lti/groups/{group}/names_and_roles?role=http%3A%2F%2Fpurl.imsglobal.org%2Fvocab%2Flis%2Fv2%2Fmembership%23Manager", None, "nrps"),
    ("group nrps missing group", "GET", "/api/lti/groups/999999999/names_and_roles", None, "nrps"),
    # 3. POST /api/lti/accounts/:account_id/external_tools (error/auth/locked branches)
    ("aet create no token", "POST", "/api/lti/accounts/{acctx}/external_tools", lambda w: {"client_id": str(w["locked_dk"])}, None),
    ("aet create wrong scope", "POST", "/api/lti/accounts/{acctx}/external_tools", lambda w: {"client_id": str(w["locked_dk"])}, "aet_ro"),
    ("aet create missing client_id", "POST", "/api/lti/accounts/{acctx}/external_tools", {}, "aet"),
    ("aet create other acct dk", "POST", "/api/lti/accounts/{acctx}/external_tools", lambda w: {"client_id": str(w["other_dk"])}, "aet"),
    ("aet create locked dk 403", "POST", "/api/lti/accounts/{acctx}/external_tools", lambda w: {"client_id": str(w["locked_dk"])}, "aet"),
    # 4. DELETE /api/lti/accounts/:account_id/external_tools/:id
    ("aet destroy no token", "DELETE", "/api/lti/accounts/{acctx}/external_tools/{del_tool}", None, None),
    ("aet destroy wrong scope", "DELETE", "/api/lti/accounts/{acctx}/external_tools/{del_tool}", None, "aet_ro"),
    ("aet destroy missing tool", "DELETE", "/api/lti/accounts/{acctx}/external_tools/999999999", None, "aet"),
    ("aet destroy active tool", "DELETE", "/api/lti/accounts/{acctx}/external_tools/{del_tool}", None, "aet"),
    ("aet destroy already deleted", "DELETE", "/api/lti/accounts/{acctx}/external_tools/{del_tool}", None, "aet"),
]

sys.exit(0 if run(cases, RAILS, RUST, S, mask_cols=("identity_hash",)) else 1)
