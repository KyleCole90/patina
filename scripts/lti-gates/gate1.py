"""Gate 1 for lti-gates: HTTP + DB row diff (rust/scripts/lti-tail2/gate.py)
per case set. Usage: gate1.py SET RAILS RUST SETUP_JSON (run.sh SET)."""
import json, os, sys
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "lti-tail2"))
import urllib.request
import gate
from gate import run

_request = gate.request


def _override(base, method, path, body, tok, ctype):
    """`POST>GET`: a POST that `Rack::MethodOverride` routes as a GET, as
    request specs send `get ..., as: :json`."""
    if method != "POST>GET":
        return _request(base, method, path, body, tok, ctype)
    orig = urllib.request.Request

    def with_header(*a, **k):
        k["headers"] = dict(k.get("headers") or {}, **{"X-Http-Method-Override": "GET"})
        return orig(*a, **k)

    urllib.request.Request = with_header
    try:
        return _request(base, "POST", path, body, tok, ctype)
    finally:
        urllib.request.Request = orig


gate.request = _override

SET, RAILS, RUST, S = sys.argv[1], sys.argv[2], sys.argv[3], json.loads(sys.argv[4])
F = "application/x-www-form-urlencoded"
RL = "/api/v1/courses/{course}/lti_resource_links"
REG = "/api/v1/accounts/{root}/lti_registrations/{reg}"


def form(t):
    """A form body (gate.py JSON-encodes anything but bytes)."""
    return lambda w: t.format(**w).encode()

rl = [
    ("index admin", "GET", RL, None, "admin_tok"),
    ("index per_page 2", "GET", RL + "?per_page=2", None, "admin_tok"),
    ("index page 2", "GET", RL + "?per_page=2&page={page2}", None, "admin_tok"),
    ("index bad bookmark", "GET", RL + "?page=bookmark:WzFd", None, "admin_tok"),
    ("index include_deleted", "GET", RL + "?include_deleted=true", None, "admin_tok"),
    ("index teacher", "GET", RL, None, "teacher_tok"),
    ("index student", "GET", RL, None, "student_tok"),
    ("index outsider", "GET", RL, None, "outsider_tok"),
    ("index logged out", "GET", RL, None, None),
    ("index missing course", "GET", "/api/v1/courses/999999999/lti_resource_links", None, "admin_tok"),
    ("index missing course logged out", "GET", "/api/v1/courses/999999999/lti_resource_links", None, None),
    ("show rc", "GET", RL + "/{rc_rl}", None, "admin_tok"),
    ("show lookup", "GET", RL + "/lookup_uuid:{rc_lookup}", None, "admin_tok"),
    ("show rluuid", "GET", RL + "/resource_link_uuid:{rc_rluuid}", None, "admin_tok"),
    ("show bad uuid", "GET", RL + "/lookup_uuid:nope", None, "admin_tok"),
    ("show module item", "GET", RL + "/{mi_rl}", None, "admin_tok"),
    ("show assignment", "GET", RL + "/{asg_rl}", None, "admin_tok"),
    ("show collab", "GET", RL + "/{co_rl}", None, "teacher_tok"),
    ("show deleted", "GET", RL + "/{del_rl}", None, "admin_tok"),
    ("show deleted include", "GET", RL + "/{del_rl}?include_deleted=1", None, "admin_tok"),
    ("show other course", "GET", RL + "/{other_rl}", None, "admin_tok"),
    ("show student", "GET", RL + "/{rc_rl}", None, "student_tok"),
    ("create", "POST", RL, form("url={tool_url}/x&title=T&custom[k]=v"), "admin_tok", F),
    ("create json", "POST", RL, lambda w: {"url": w["tool_url"], "custom": {"q": "r"}}, "admin_tok"),
    ("create no tool", "POST", RL, form("url=https://nope.example.com/x"), "admin_tok", F),
    ("create bad url", "POST", RL, form("url=hello%20world!"), "admin_tok", F),
    ("create bad custom", "POST", RL, form("url={tool_url}&custom=hello"), "admin_tok", F),
    ("create no url", "POST", RL, form("title=x"), "admin_tok", F),
    ("create teacher", "POST", RL, form("url={tool_url}"), "teacher_tok", F),
    ("create student", "POST", RL, form("url={tool_url}"), "student_tok", F),
    ("bulk", "POST", RL + "/bulk", lambda w: [{"url": w["tool_url"], "title": "B1"}, {"url": w["tool_url"], "title": "B2", "custom": {"h": "w"}}], "admin_tok"),
    ("bulk errors", "POST", RL + "/bulk", lambda w: [{"url": "hello world!"}, {"url": w["tool_url"], "custom": "x"}, {"url": "https://nope.example.com"}], "admin_tok"),
    ("bulk too many", "POST", RL + "/bulk", lambda w: [{"url": w["tool_url"]}] * 101, "admin_tok"),
    ("update url", "PUT", RL + "/{rc_rl}", form("url={tool_url}/deeplink"), "admin_tok", F),
    ("update same", "PUT", RL + "/{rc2_rl}", form(""), "admin_tok", F),
    ("update custom", "PUT", RL + "/{rc2_rl}", form("custom[hello]=world"), "admin_tok", F),
    ("update mismatch", "PUT", RL + "/{rc_rl}", form("url=https://other.example.com/x"), "admin_tok", F),
    ("update tool", "PUT", RL + "/{mi_rl}", form("context_external_tool_id={sub_tool}"), "admin_tok", F),
    ("update bad tool", "PUT", RL + "/{mi_rl}", form("context_external_tool_id=0"), "admin_tok", F),
    ("update deleted", "PUT", RL + "/{del_rl}", form("custom[a]=b"), "admin_tok", F),
    ("update other course", "PUT", RL + "/{other_rl}", form("custom[a]=b"), "admin_tok", F),
    ("destroy module item", "DELETE", RL + "/{mi_rl}", None, "admin_tok"),
    ("destroy assignment", "DELETE", RL + "/{asg_rl}", None, "admin_tok"),
    ("destroy collab", "DELETE", RL + "/{co_rl}", None, "admin_tok"),
    ("destroy deleted", "DELETE", RL + "/lookup_uuid:{del_lookup}?include_deleted=true", None, "admin_tok"),
    ("destroy teacher", "DELETE", RL + "/{rc2_rl}", None, "student_tok"),
    ("destroy rc", "DELETE", RL + "/resource_link_uuid:{rc_rluuid}", None, "admin_tok"),
]

dep = [
    ("list", "GET", REG + "/deployments", None, "admin_tok"),
    ("list per_page 1", "GET", REG + "/deployments?per_page=1", None, "admin_tok"),
    ("list missing reg", "GET", "/api/v1/accounts/{root}/lti_registrations/999999999/deployments", None, "admin_tok"),
    ("list teacher", "GET", REG + "/deployments", None, "teacher_tok"),
    ("list logged out", "GET", REG + "/deployments", None, None),
    ("list sub-account", "GET", "/api/v1/accounts/{sub}/lti_registrations/{reg}/deployments", None, "admin_tok"),
    ("show", "GET", REG + "/deployments/{tool}", None, "admin_tok"),
    ("show sub tool", "GET", REG + "/deployments/{sub_tool}", None, "admin_tok"),
    ("show missing", "GET", REG + "/deployments/999999999", None, "admin_tok"),
    ("list_controls", "GET", REG + "/deployments/{tool}/controls", None, "admin_tok"),
    ("list_controls per_page 1", "GET", REG + "/deployments/{tool}/controls?per_page=1", None, "admin_tok"),
    ("list_controls sub", "GET", REG + "/deployments/{sub_tool}/controls", None, "admin_tok"),
    ("controls index", "GET", REG + "/controls", None, "admin_tok"),
    ("controls index per_page 2", "GET", REG + "/controls?per_page=2", None, "admin_tok"),
    ("controls index student", "GET", REG + "/controls", None, "student_tok"),
    ("controls show", "GET", REG + "/controls/{ctl_sub}", None, "admin_tok"),
    ("controls show course", "GET", REG + "/controls/{ctl_course}", None, "admin_tok"),
    ("controls show primary", "GET", REG + "/controls/{ctl_primary}", None, "admin_tok"),
    ("controls show missing", "GET", REG + "/controls/999999999", None, "admin_tok"),
]

ccw = [
    ("control update", "PUT", REG + "/controls/{ctl_sub}", form("available=true&comment=hi"), "admin_tok", F),
    ("control update same", "PUT", REG + "/controls/{ctl_subsub}", lambda w: {"available": True}, "admin_tok"),
    ("control update student", "PUT", REG + "/controls/{ctl_sub}", form("available=false"), "student_tok", F),
    ("control update missing", "PUT", REG + "/controls/999999999", form("available=false"), "admin_tok", F),
    ("control delete primary", "DELETE", REG + "/controls/{ctl_primary}", None, "admin_tok"),
    ("control delete sub (and its course child)", "DELETE", REG + "/controls/{ctl_sub}", None, "admin_tok"),
    ("control delete again", "DELETE", REG + "/controls/{ctl_sub}", None, "admin_tok"),
    ("controls index after", "GET", REG + "/controls", None, "admin_tok"),
]

REGS = "/api/v1/accounts/{root}/lti_registrations"
reg = [
    ("list", "GET", REGS, None, "admin_tok"),
    ("list name asc", "GET", REGS + "?sort=name&dir=asc", None, "admin_tok"),
    ("list nickname", "GET", REGS + "?sort=nickname", None, "admin_tok"),
    ("list installed_by", "GET", REGS + "?sort=installed_by&dir=asc", None, "admin_tok"),
    ("list query", "GET", REGS + "?query=Second", None, "admin_tok"),
    ("list query vendor", "GET", REGS + "?query=acme%20lg", None, "admin_tok"),
    ("list query none", "GET", REGS + "?query=zzz", None, "admin_tok"),
    ("list per_page 1", "GET", REGS + "?per_page=1", None, "admin_tok"),
    ("list page 2", "GET", REGS + "?per_page=1&page=2", None, "admin_tok"),
    ("list page 0", "GET", REGS + "?page=0", None, "admin_tok"),
    ("list bad sort", "GET", REGS + "?sort=bogus", None, "admin_tok"),
    ("list bad dir", "GET", REGS + "?dir=up", None, "admin_tok"),
    ("list includes", "GET", REGS + "?include[]=overlay&include[]=configuration&include[]=overlaid_configuration", None, "admin_tok"),
    ("list teacher", "GET", REGS, None, "teacher_tok"),
    ("list logged out", "GET", REGS, None, None),
    ("list other root", "GET", "/api/v1/accounts/999999999/lti_registrations", None, "admin_tok"),
    ("show", "GET", REGS + "/{reg}", None, "admin_tok"),
    ("show overlay", "GET", REGS + "/{reg2}?include[]=overlay", None, "admin_tok"),
    ("show overlaid", "GET", REGS + "/{reg2}?include[]=overlaid_configuration&include[]=overlaid_legacy_configuration", None, "admin_tok"),
    ("show other account", "GET", REGS + "/{other_reg}", None, "admin_tok"),
    ("show missing", "GET", REGS + "/999999999", None, "admin_tok"),
    ("show teacher", "GET", REGS + "/{reg}", None, "teacher_tok"),
    ("by client id", "GET", "/api/v1/accounts/{root}/lti_registration_by_client_id/{key}", None, "admin_tok"),
    ("by client id other", "GET", "/api/v1/accounts/{root}/lti_registration_by_client_id/{other_key}", None, "admin_tok"),
    ("by client id missing", "GET", "/api/v1/accounts/{root}/lti_registration_by_client_id/999999999", None, "admin_tok"),
    ("by utid", "GET", REGS + "/by_utid/{utid}", None, "admin_tok"),
    ("by utid missing", "GET", REGS + "/by_utid/nope", None, "admin_tok"),
    ("install status", "GET", REGS + "/install_status/{key}", None, "admin_tok"),
    ("install status other", "GET", REGS + "/install_status/{other_key}", None, "admin_tok"),
    ("context_search", "GET", REG + "/deployments/{tool}/context_search", None, "admin_tok"),
    ("context_search term", "GET", REG + "/deployments/{tool}/context_search?search_term=sub", None, "admin_tok"),
    ("context_search id", "GET", REG + "/deployments/{tool}/context_search?search_term={sub_course}", None, "admin_tok"),
    ("context_search children", "GET", REG + "/deployments/{tool}/context_search?only_children_of={sub}", None, "admin_tok"),
    ("context_search bad children", "GET", REG + "/deployments/{tool}/context_search?only_children_of={other_course}", None, "admin_tok"),
    ("context_search sub tool", "GET", REG + "/deployments/{sub_tool}/context_search", None, "admin_tok"),
    ("context_search missing", "GET", REG + "/deployments/999999999/context_search", None, "admin_tok"),
    ("context_search teacher", "GET", REG + "/deployments/{tool}/context_search", None, "teacher_tok"),
    ("context_search override", "POST>GET", REG + "/deployments/{tool}/context_search", lambda w: {"search_term": "LG"}, "admin_tok"),
    ("context_search plain post", "POST", REG + "/deployments/{tool}/context_search", lambda w: {}, "admin_tok"),
]

sets = {"rl": rl, "dep": dep, "ccw": ccw, "reg": reg}
cases = [c for name in SET.split(",") for c in sets[name]]
sys.exit(0 if run(cases, RAILS, RUST, S) else 1)
