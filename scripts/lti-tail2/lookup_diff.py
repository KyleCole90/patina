"""Gate 1: LTI account lookup and feature flags (fixture: nrps_setup.rb).
Usage: RAILS RUST SETUP_JSON"""
import json, sys
from gate import run
RAILS, RUST, S = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
A = "/api/lti/accounts/{sub}"
F = "/api/lti/accounts/{sub}/feature_flags/"
C = "/api/lti/courses/{course}/feature_flags/"
cases = [
    ("lookup no token", "GET", A, None, None),
    ("lookup expired", "GET", A, None, "expired"),
    ("lookup wrong scope", "GET", A, None, "tok"),
    ("lookup other root key", "GET", A, None, "look_acct"),
    ("lookup sub account", "GET", A, None, "look"),
    ("lookup root", "GET", "/api/lti/accounts/{root}", None, "look"),
    ("lookup missing", "GET", "/api/lti/accounts/999999999", None, "look"),
    ("lookup other root", "GET", "/api/lti/accounts/{other_root}", None, "look_acct"),
    ("ff no token", "GET", F + "lti_asset_processor", None, None),
    ("ff wrong scope", "GET", F + "lti_asset_processor", None, "tok"),
    ("ff account saved flag", "GET", F + "lti_asset_processor", None, "look"),
    ("ff account default", "GET", F + "lti_asset_processor_discussions", None, "look"),
    ("ff unknown feature", "GET", F + "no_such_feature", None, "look"),
    ("ff course", "GET", C + "lti_asset_processor", None, "look"),
    ("ff course by lti_context_id", "GET", "/api/lti/courses/{ctx}/feature_flags/lti_asset_processor", None, "look"),
    ("ff course feature", "GET", C + "course_paces", None, "look"),
    ("ff other root key", "GET", C + "lti_asset_processor", None, "look_acct"),
    ("ds no token", "GET", "/api/lti/accounts/{root}/data_services", None, None),
    ("ds wrong scope", "GET", "/api/lti/accounts/{root}/data_services", None, "look"),
    ("ds index", "GET", "/api/lti/accounts/{root}/data_services", None, "ds"),
    ("ds index by lti_context_id", "GET", "/api/lti/accounts/{acctx}/data_services", None, "ds"),
    ("ds show", "GET", "/api/lti/accounts/{root}/data_services/abc", None, "ds"),
    ("ds create", "POST", "/api/lti/accounts/{root}/data_services", {"subscription": {"ContextType": "root_account", "ContextId": "x"}}, "ds"),
    ("ds update", "PUT", "/api/lti/accounts/{root}/data_services/abc", {"subscription": {"Foo": "bar"}}, "ds"),
    ("ds destroy", "DELETE", "/api/lti/accounts/{root}/data_services/abc", None, "ds"),
    ("aet no token", "GET", "/api/lti/accounts/{acctx}/external_tools", None, None),
    ("aet wrong scope", "GET", "/api/lti/accounts/{acctx}/external_tools", None, "ds"),
    ("aet index", "GET", "/api/lti/accounts/{acctx}/external_tools?per_page=3", None, "aet"),
    ("aet index page 2", "GET", "/api/lti/accounts/{acctx}/external_tools?per_page=3&page=2", None, "aet"),
    ("aet show", "GET", "/api/lti/accounts/{acctx}/external_tools/{tool}", None, "aet"),
    ("aet show missing", "GET", "/api/lti/accounts/{acctx}/external_tools/999999999", None, "aet"),
]
sys.exit(0 if run(cases, RAILS, RUST, S) else 1)
