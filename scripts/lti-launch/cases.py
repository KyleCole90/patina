"""Gate 1 cases for wave 22 lti-launch: LTI 1.3 launches from course
external_tools#show and from module items. Launches write opaque ids and
asset access rows, so every case gets a full DB diff."""
import importlib.util, os
_spec = importlib.util.spec_from_file_location(
    "fixups_cases", os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "fixups", "cases.py"))
_fx = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(_fx)
Case, HTML = _fx.Case, _fx.HTML


def show13_cases(s):
    c = s["course"]
    show = f"/courses/{c}/external_tools"
    return [
        Case("show13 course tool teacher", f"{show}/{s['ctool']}", "teacher", accept=HTML, write=True),
        Case("show13 course tool student", f"{show}/{s['ctool']}", "s1", accept=HTML, write=True),
        Case("show13 course tool observer", f"{show}/{s['ctool']}", "obs", accept=HTML, write=True),
        Case("show13 course tool borderless", f"{show}/{s['ctool']}?display=borderless", "s1", accept=HTML, write=True),
        Case("show13 course tool in_rce", f"{show}/{s['ctool']}?display=in_rce", "teacher", accept=HTML, write=True),
        Case("show13 launch_url param", f"{show}/{s['ctool']}?launch_url=https%3A%2F%2Ftool13.example.com%2Fdeep", "s1", accept=HTML, write=True),
        Case("show13 launch_url other host", f"{show}/{s['ctool']}?launch_url=https%3A%2F%2Fevil.example.org%2Fx", "s1", accept=HTML, write=True),
        Case("show13 sub tool full_width ags", f"{show}/{s['atool']}", "s1", accept=HTML, write=True),
        Case("show13 sub tool teacher", f"{show}/{s['atool']}", "teacher", accept=HTML, write=True),
        Case("show13 sub tool link_selection", f"{show}/{s['atool']}?placement=link_selection", "teacher", accept=HTML, write=True),
        Case("show13 placement missing", f"{show}/{s['ctool']}?placement=link_selection", "teacher", accept=HTML, write=True),
        Case("show13 account_navigation in course", f"{show}/{s['ctool']}?placement=account_navigation", "teacher", accept=HTML, write=True),
        Case("show13 required_permissions student", f"{show}/{s['rtool']}", "s1", accept=HTML, write=True),
        Case("show13 required_permissions teacher", f"{show}/{s['rtool']}", "teacher", accept=HTML, write=True),
        Case("show13 deep linking course_navigation", f"{show}/{s['etool']}", "teacher", accept=HTML, write=True),
        Case("show13 outsider", f"{show}/{s['ctool']}", "outsider", accept=HTML, write=True),
        Case("show13 logged out", f"{show}/{s['ctool']}", None, accept=HTML, write=True),
        Case("show13 admin", f"{show}/{s['ctool']}", "admin", accept=HTML, write=True),
        Case("retrieve13 student", f"{show}/retrieve?url=https%3A%2F%2Ftool13.example.com%2Fr", "s1", accept=HTML, write=True),
        Case("retrieve13 teacher borderless", f"{show}/retrieve?url=https%3A%2F%2Ftool13.example.com%2Fr&display=borderless", "teacher", accept=HTML, write=True),
        Case("retrieve13 placement", f"{show}/retrieve?url=https%3A%2F%2Ftool13.example.com%2Fr&placement=course_navigation", "s1", accept=HTML, write=True),
        Case("rs13 link_selection", f"{show}/{s['atool']}/resource_selection?placement=link_selection", "teacher", accept=HTML, write=True),
        Case("rs13 link_selection student", f"{show}/{s['atool']}/resource_selection?placement=link_selection", "s1", accept=HTML, write=True),
        Case("rs13 course_navigation", f"{show}/{s['ctool']}/resource_selection?placement=course_navigation", "teacher", accept=HTML, write=True),
        Case("rs13 editor deep link", f"{show}/{s['etool']}/resource_selection?editor=1", "teacher", accept=HTML, write=True),
        Case("rs13 editor deep link placement", f"{show}/{s['etool']}/resource_selection?placement=editor_button", "teacher", accept=HTML, write=True),
        Case("show13 hidden by context control", f"{show}/{s['htool']}", "teacher", accept=HTML, write=True),
        Case("retrieve13 hidden by context control", f"{show}/retrieve?url=https%3A%2F%2Fhidden13.example.com%2Fh", "teacher", accept=HTML, write=True),
        Case("retrieve13 outsider", f"{show}/retrieve?url=https%3A%2F%2Ftool13.example.com%2Fr", "outsider", accept=HTML, write=True),
    ]


def item13_cases(s):
    c = s["course"]
    return [
        Case("item13 link student", f"/courses/{c}/modules/items/{s['item_link']}", "s1", accept=HTML, write=True),
        Case("item13 link teacher", f"/courses/{c}/modules/items/{s['item_link']}", "teacher", accept=HTML, write=True),
        Case("item13 bare student", f"/courses/{c}/modules/items/{s['item_bare']}", "s1", accept=HTML, write=True),
        Case("item13 bare outsider", f"/courses/{c}/modules/items/{s['item_bare']}", "outsider", accept=HTML, write=True),
        Case("item13 logged out", f"/courses/{c}/modules/items/{s['item_link']}", None, accept=HTML, write=True),
    ]


def acct13_cases(s):
    r, sub = s["root"], s["sub"]
    return [
        Case("acct13 root admin", f"/accounts/{r}/external_tools/{s['etool']}", "admin", accept=HTML, write=True),
        Case("acct13 root admin in_rce", f"/accounts/{r}/external_tools/{s['etool']}?display=in_rce", "admin", accept=HTML, write=True),
        Case("acct13 sub admin", f"/accounts/{sub}/external_tools/{s['etool']}", "admin", accept=HTML, write=True),
        Case("acct13 perms admin", f"/accounts/{r}/external_tools/{s['rtool']}", "admin", accept=HTML, write=True),
        Case("acct13 course tool not here", f"/accounts/{r}/external_tools/{s['ctool']}", "admin", accept=HTML, write=True),
        Case("acct13 student", f"/accounts/{r}/external_tools/{s['etool']}", "s1", accept=HTML, write=True),
        Case("acct13 logged out", f"/accounts/{r}/external_tools/{s['etool']}", None, accept=HTML, write=True),
        Case("user13 student", f"/users/{s['s1_id']}/external_tools/{s['etool']}", "s1", accept=HTML, write=True),
        Case("user13 teacher", f"/users/{s['teacher_id']}/external_tools/{s['etool']}", "teacher", accept=HTML, write=True),
        Case("user13 no placement", f"/users/{s['s1_id']}/external_tools/{s['ctool']}", "s1", accept=HTML, write=True),
        Case("user13 logged out", f"/users/{s['s1_id']}/external_tools/{s['etool']}", None, accept=HTML, write=True),
    ]


JSON = "application/json"


def content_cases(s):
    r = s["root"]
    red = "/external_content/success/external_tool_redirect"
    return [
        Case("cancel json", "/external_content/cancel/external_tool_dialog", "teacher", accept=JSON, write=True),
        Case("cancel json logged out", "/external_content/cancel/external_tool_dialog", None, accept=JSON, write=True),
        Case("cancel html", "/external_content/cancel/external_tool_dialog", "teacher", accept=HTML, write=True),
        Case("success redirect json", f"{red}?return_type=url&url=http%3A%2F%2Fa.example.com", "teacher", accept=JSON, write=True),
        Case("success acct dialog json", f"/accounts/{r}/external_content/success/external_tool_dialog?return_type=url&url=http%3A%2F%2Fa.example.com",
             "admin", accept=JSON, write=True),
        Case("success acct dialog json missing", "/accounts/999999/external_content/success/external_tool_dialog", "admin", accept=JSON, write=True),
        Case("success redirect bad url", f"{red}?return_type=lti_launch_url&url=http%3A%2F%2Fa%20b.example.com%2F", "teacher", accept=HTML, write=True),
        Case("success redirect unicode url", f"{red}?return_type=basic_lti&url=http%3A%2F%2Fa.example.com%2F%C3%A9", "teacher", accept=HTML, write=True),
        Case("success redirect opaque url", f"{red}?return_type=lti_launch_url&url=urn%3Aisbn%3A123", "teacher", accept=HTML, write=True),
        Case("success dialog no context", "/external_content/success/external_tool_dialog?return_type=url&url=http%3A%2F%2Fa.example.com%2Fx&text=T", "teacher", accept=HTML, write=True),
        Case("success dialog no context image", "/external_content/success/external_tool_dialog?return_type=image_url&url=http%3A%2F%2Fa.example.com%2Fx.png&width=10", None, accept=HTML, write=True),
        Case("success dialog no context json", "/external_content/success/external_tool_dialog?return_type=url&url=http%3A%2F%2Fa.example.com%2Fx", "teacher", accept=JSON, write=True),
        Case("success group dialog json", f"/groups/999999/external_content/success/external_tool_dialog", "teacher", accept=JSON, write=True),
        Case("cancel xhr json", "/external_content/cancel/external_tool_dialog", "teacher", accept=JSON, headers={"X-Requested-With": "XMLHttpRequest"}, write=True),
        Case("success redirect javascript url", f"{red}?return_type=lti_launch_url&url=javascript%3Aalert(1)", None, accept=HTML, write=True),
    ]


def authorize_cases(s):
    from urllib.parse import urlencode
    def q(hint, client_id=None, **extra):
        p = {"client_id": s["key1"] if client_id is None else client_id, "login_hint": "x", "lti_message_hint": s[hint],
             "nonce": "n", "prompt": "none", "redirect_uri": "https://tool13.example.com/launch", "response_mode": "form_post",
             "response_type": "id_token", "scope": "openid", "state": "st"}
        p.update(extra)
        p = {k: v for k, v in p.items() if v is not None}
        return "/api/lti/authorize?" + urlencode(p)
    return [
        Case("authorize bad course", q("hint_bad_course"), "teacher", accept=HTML, write=True),
        Case("authorize bad course logged out", q("hint_bad_course"), None, accept=HTML, write=True),
        Case("authorize bad account", q("hint_bad_account"), "admin", accept=HTML, write=True),
        Case("authorize bad client_id", q("hint_course", client_id="abc"), "teacher", accept=HTML, write=True),
        Case("authorize missing client", q("hint_course", client_id="999999"), "teacher", accept=HTML, write=True),
        Case("authorize client_id junk suffix", q("hint_course", client_id=f"{s['key1']}xyz"), "teacher", accept=HTML, write=True),
        Case("authorize json bad course", q("hint_bad_course"), "teacher", accept=JSON, write=True),
        Case("authorize no redirect_uri", q("hint_course", redirect_uri=None), "teacher", accept=HTML, write=True),
        Case("authorize no redirect_uri logged out", q("hint_course", redirect_uri=None), None, accept=HTML, write=True),
        Case("authorize unregistered redirect_uri", q("hint_course", redirect_uri="https://evil.example.org/x"), "teacher", accept=HTML, write=True),
    ]


def misc_cases(s):
    c = s["course"]
    bulk = f"/api/v1/courses/{c}/lti_resource_links/bulk"
    return [
        Case("rl bulk object body", bulk, "teacher", "POST", json_body={"x": 1}, write=True),
        Case("rl bulk string body", bulk, "teacher", "POST", json_body="x", write=True),
        Case("rl bulk number body", bulk, "teacher", "POST", json_body=5, write=True),
        Case("rl bulk empty list", bulk, "teacher", "POST", json_body=[], write=True),
        Case("dlr sis course", "/courses/sis_course_id:SIS-C1/deep_linking_response", "teacher", "POST", accept=HTML, form={"JWT": "bad"}, write=True),
        Case("dlr course abc", "/courses/abc/deep_linking_response", "teacher", "POST", accept=HTML, form={"JWT": "bad"}, write=True),
        Case("dlr account self", "/accounts/self/deep_linking_response", "admin", "POST", accept=HTML, form={"JWT": "bad"}, write=True),
        Case("dlr account site_admin", "/accounts/site_admin/deep_linking_response", "admin", "POST", accept=HTML, form={"JWT": "bad"}, write=True),
        Case("dlr group missing", "/groups/999999/deep_linking_response", "admin", "POST", accept=HTML, form={"JWT": "bad"}, write=True),
    ]


def inv_cases(s):
    c, r = s["course"], s["root"]
    out = []
    for t in ("badtool", "domtool"):
        out += [
            Case(f"inv {t} course show", f"/courses/{c}/external_tools/{s[t]}", "teacher", accept=HTML, write=True),
            Case(f"inv {t} account show", f"/accounts/{r}/external_tools/{s[t]}", "admin", accept=HTML, write=True),
            Case(f"inv {t} user show", f"/users/{s['teacher_id']}/external_tools/{s[t]}", "teacher", accept=HTML, write=True),
            Case(f"inv {t} resource_selection", f"/courses/{c}/external_tools/{s[t]}/resource_selection?placement=course_navigation", "teacher", accept=HTML, write=True),
        ]
    out += [
        Case("inv retrieve bad url", f"/courses/{c}/external_tools/retrieve?url=https%3A%2F%2Ftool11.example.com%2Fa%20b", "teacher", accept=HTML, write=True),
        Case("inv retrieve domain tool", f"/courses/{c}/external_tools/retrieve?url=https%3A%2F%2Ftool11.example.com%2Fz", "teacher", accept=HTML, write=True),
    ]
    return out


def unv_cases(s):
    """Run with SEED_EXTRA=unverified.rb: the root requires confirmed
    email and the teacher's email is unconfirmed."""
    c, r = s["course"], s["root"]
    out = []
    for who in ("teacher", None, "s1"):
        n = who or "logged out"
        out += [
            Case(f"unv course show {n}", f"/courses/{c}/external_tools/{s['ctool']}", who, accept=HTML, write=True),
            Case(f"unv rs {n}", f"/courses/{c}/external_tools/{s['ctool']}/resource_selection?placement=course_navigation", who, accept=HTML, write=True),
            Case(f"unv rs editor {n}", f"/courses/{c}/external_tools/{s['etool']}/resource_selection?placement=editor_button", who, accept=HTML, write=True),
        ]
    out += [
        Case("unv account show admin", f"/accounts/{r}/external_tools/{s['etool']}", "admin", accept=HTML, write=True),
        Case("unv course show referer", f"/courses/{c}/external_tools/{s['ctool']}", "teacher", accept=HTML, write=True,
             headers={"Referer": f"http://www.example.com/courses/{c}/modules"}),
    ]
    return out


def nooidc_cases(s):
    """Run with SEED_EXTRA=nooidc.rb: a 1.3 key without an
    oidc_initiation_url posts its login form to the tool's launch_url."""
    c, t = s["course"], s["notool"]
    show = f"/courses/{c}/external_tools/{t}"
    return [
        Case("nooidc assignment student", f"/courses/{c}/assignments/{s['noasg']}", "s1", accept=HTML, write=True),
        Case("nooidc assignment teacher", f"/courses/{c}/assignments/{s['noasg']}", "teacher", accept=HTML, write=True),
        Case("nooidc module item", f"/courses/{c}/modules/items/{s['noitem']}", "s1", accept=HTML, write=True),
        Case("nooidc show", show, "teacher", accept=HTML, write=True),
        Case("nooidc show course_navigation", f"{show}?placement=course_navigation", "teacher", accept=HTML, write=True),
        Case("nooidc show link_selection", f"{show}?placement=link_selection", "teacher", accept=HTML, write=True),
        Case("nooidc rs link_selection", f"{show}/resource_selection?placement=link_selection", "teacher", accept=HTML, write=True),
        Case("nooidc rs editor deep link", f"{show}/resource_selection?placement=editor_button", "teacher", accept=HTML, write=True),
        Case("nooidc show launch_url param", f"{show}?launch_url=https%3A%2F%2Fnooidc.example.com%2Fdeep", "s1", accept=HTML, write=True),
        Case("nooidc retrieve", f"/courses/{c}/external_tools/retrieve?url=https%3A%2F%2Fnooidc.example.com%2Fr", "s1", accept=HTML, write=True),
        Case("nooidc outsider", f"/courses/{c}/assignments/{s['noasg']}", "outsider", accept=HTML, write=True),
    ]


SETS = {"nooidc": nooidc_cases, "unv": unv_cases, "inv": inv_cases, "misc": misc_cases, "authorize": authorize_cases, "content": content_cases, "show13": show13_cases, "item13": item13_cases, "acct13": acct13_cases}
