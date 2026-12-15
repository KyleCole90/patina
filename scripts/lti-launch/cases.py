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


def token(value):
    import base64, json
    return base64.urlsafe_b64encode(json.dumps(value, separators=(",", ":")).encode()).decode().rstrip("=")


def mock_cases(s):
    def ui(name, value, who=None):
        return Case("mock " + name, "/test/mock_lti/ui", who, "POST", accept=HTML,
                    form={} if value is None else {"id_token": value}, write=True)

    def jwt(claims):
        return token({"alg": "none"}) + "." + token(claims) + "."

    dl = "https://purl.imsglobal.org/spec/lti-dl/claim/deep_linking_settings"
    eula = "https://purl.imsglobal.org/spec/lti/claim/eulaservice"
    pns = "https://purl.imsglobal.org/spec/lti/claim/platformnotificationservice"
    return [
        ui("missing", None), ui("bad token", "bad"), ui("bad header", "a.e30."),
        ui("bad JSON", "e30.eA."), ui("extra part", "e30.e30.x.y"),
        ui("bad deep settings", jwt({dl: "x"})), ui("bad eula", jwt({eula: 5})),
        ui("bad pns", jwt({pns: []})), ui("bad logged in", "bad", "outsider"),
        ui("data hash", jwt({dl: {"data": {"a": "<text>"}}, eula: {"url": 33}})),
        ui("data false", jwt({dl: {"data": False}}), "teacher"),
        ui("no signature", "e30.e30"),
    ]


def links_cases(s):
    path = f"/api/v1/courses/{s['course']}/lti_resource_links"
    link = f"{path}/{s['rich']}"
    return [
        Case("links delete " + str(who), link, who, "DELETE", write=True)
        for who in ("teacher", "s1", "outsider", None)
    ] + [
        Case("links module", f"{path}/{s['rl']}", "teacher", "DELETE", write=True),
        Case("links assignment", f"{path}/{s['assignment_rl']}", "teacher", write=True),
    ] + [
        Case("links bookmark " + t, path + "?page=bookmark:" + token([t, 1]), "teacher", write=True)
        for t in ("bad", "2021-02-03", "2031-02-03")
    ] + [
        Case("links bulk " + str(body), path + "/bulk", "teacher", "POST", json_body=body, write=True)
        for body in ({"_json": {"url": "x"}}, {"_json": {"0": {"url": "x"}}},
                     [3, None, "bad"], [None, {"url": "unknown"}], [{"url": {}}])
    ] + [
        Case("links create " + url, path, "teacher", "POST", json_body={"url": url}, write=True)
        for url in ("relative", "http://bad:abc", "urn:isbn:123", "https://[::1]/path", "a b")
    ]


SETS.update(mock=mock_cases, links=links_cases)


def hints_cases(s):
    from urllib.parse import urlencode

    def authorize(name, key="hint_course", who="teacher", client=None, login="teacher-lti-context-id"):
        query = urlencode(dict(client_id=client or s["key1"], login_hint=login, lti_message_hint=s[key],
                               nonce="n", prompt="none", redirect_uri="https://tool13.example.com/launch",
                               response_mode="form_post", response_type="id_token", scope="openid", state="st"))
        return Case("hint " + name, "/api/lti/authorize?" + query, who, accept=HTML, write=True)

    def cached(name, raw):
        case = authorize("cached " + name)
        case.launch = ("Course:external_tool:id_token:nope", raw)
        return case

    return [cached("no payload", "{}"), cached("no assoc", '{"post_payload":{}}'),
            cached("no signing key", '{"post_payload":{},"assoc_tool_data":{}}'),
            cached("invalid JSON", 'x')] + [authorize(k, k) for k in ("no_verifier", "no_context", "text_context", "no_type", "bad_type",
                                       "parent", "other_shard")] + [
        authorize("new student", who="s1"), authorize("outsider", who="outsider"),
        authorize("logged out", who=None), authorize("client separators", client=f'{s["key1"]:_}'),
        authorize("client overflow", client="9" * 25), authorize("missing key new student", who="s1", client="999999"),
    ]


def jwt_cases(s):
    from urllib.parse import urlencode

    def jwt(tool, url, who="teacher", **extra):
        q = urlencode(dict(tool_id=s[tool], tool_launch_url="https://" + url, **extra))
        return Case(f"jwt {tool} {who} {extra}", f"/api/lti/courses/{s['course']}/jwt_token?{q}", who, write=True)

    return [jwt("good", "one.example.com/launch", who) for who in ("teacher", "outsider", None)] + [
        jwt("good", "one.example.com/launch", selection="<b>Hello world</b>"),
        jwt("ctool", "tool13.example.com/launch"), jwt("badtool", "tool11.example.com/a b"),
        jwt("domtool", "tool11.example.com/x"),
    ]


SETS["edges"] = lambda s: links_cases(s) + hints_cases(s) + jwt_cases(s)


def selection_cases(s):
    from urllib.parse import urlencode
    tools = f"/courses/{s['course']}/external_tools"
    url = "https://one.example.com/launch"
    base = f"{tools}/{s['good']}"
    rs = base + "/resource_selection"
    q = urlencode({"selection": "<b>A & B</b>"})
    return [Case("selection " + name, path, who, accept=HTML, write=True) for name, path, who in (
        ("show", base + "?" + q, "teacher"),
        ("retrieve", tools + "/retrieve?url=" + url + "&" + q, "teacher"),
        ("ordinary", rs + "?" + q, "teacher"),
        ("placement", rs + "?placement=course_navigation&" + q, "teacher"),
        ("unknown", rs + "?placement=bad", "teacher"),
        ("other placement", rs + "?placement=link_selection", "teacher"),
        ("url", rs + "?url=other", "teacher"),
        ("outsider", rs + "?" + q, "outsider"),
        ("logged out", rs + "?" + q, None),
        ("bad id", tools + "/bad", "teacher"),
        ("cross shard", tools + "/9876000000000001", "teacher"),
    )]


SETS["selection"] = selection_cases


def session_cases(s):
    from urllib.parse import urlencode
    course = f"/courses/{s['course']}"
    base = f"/api/v1{course}/external_tools/sessionless_launch?"
    def launch(name, who="token", **params):
        headers = {"Authorization": "Bearer " + s["token"]} if who == "token" else {}
        return Case("session " + name, base + urlencode(params), None if headers else who, headers=headers, write=True)
    return [
        launch("id", id=s["ctool"]),
        launch("placement", id=s["ctool"], launch_type="course_navigation"),
        # Several deployments in links.rb share the default URL. Use a unique match.
        launch("url", url="https://vars13.example.com/launch" if "vars13" in s else "https://tool13.example.com/launch"),
        launch("url and id", id=s["ctool"], url="https://tool13.example.com/launch"),
        launch("lookup", resource_link_lookup_uuid=s["lookup"]),
        launch("missing", resource_link_lookup_uuid="00000000-0000-0000-0000-000000000000"),
        launch("module", launch_type="module_item", module_item_id=s["item"]),
        launch("assessment", launch_type="assessment", assignment_id=s["assessment"]),
        launch("student assessment", "s1", launch_type="assessment", assignment_id=s["assessment"]),
        launch("teacher", "teacher", id=s["ctool"]),
        launch("outsider", "outsider", id=s["ctool"]),
        launch("logged out", None, id=s["ctool"]),
        launch("bad url", "teacher", id=s["badtool"]),
        Case("size", f"{course}/external_tools/{s['size']}", "teacher", accept=HTML, write=True),
        Case("authorize redirect without domain", "/api/lti/authorize_redirect?lti_message_hint=" + s["no_verifier"],
             None, accept=HTML, write=True),
    ]


SETS["sessions"] = lambda s: selection_cases(s) + session_cases(s)


def jwk_cases(s):
    from urllib.parse import urlencode
    endpoint = "/api/lti/developer_key/update_public_jwk"
    jwk = dict(kty="RSA", e="AQAB", n="abc123", kid="k1", alg="RS256", use="sig")
    fields = {f"developer_key[public_jwk][{k}]": v for k, v in jwk.items()}
    def update(name, suffix="", token="jwk", **kw):
        headers = {"Authorization": "Bearer " + s[token]} if token else {}
        return Case("jwk " + name, endpoint + suffix, None, "PUT", headers=headers, write=True, **kw)
    return [
        update("flags", token="invalid_flags", form=fields), update("normalize", token="normalize", form=fields),
        update("form", form=fields), update("query", "?" + urlencode(fields)),
        update("missing", form={"extra": "v"}), update("scalar", form={"developer_key": "bad"}),
        update("invalid", form={"developer_key[public_jwk][kid]": "x"}),
        update("logged out", token=False, form=fields), update("json", json_body={"developer_key": {"public_jwk": jwk}}),
    ]


SETS["w23"] = lambda s: mock_cases(s) + SETS["edges"](s) + SETS["sessions"](s) + jwk_cases(s)


def returns_cases(s):
    from urllib.parse import urlencode
    import json
    base = "/external_content/success/"
    dialog = base + "external_tool_dialog"
    red = base + "external_tool_redirect"
    course = f"/courses/{s['course']}"
    user = f"/users/{s['teacher_id']}"
    def get(name, path=dialog, who="teacher", **params):
        return Case("return " + name, path + "?" + urlencode(params), who, accept=HTML, write=True)
    def post(name, path=dialog, **params):
        return Case("return " + name, path, "teacher", "POST", accept=HTML, form=params, write=True)
    graph = {"@context": "http://purl.imsglobal.org/ctx/lti/v1/ContentItem", "@graph": [
        {"@type": "ContentItem", "@id": "abc", "text": "hello", "url": "https://x", "ignored": 123},
        {"@type": "LtiLinkItem", "url": "https://x/a b", "placementAdvice": {"presentationDocumentTarget": "iframe"}},
    ]}
    return [
        get("unknown", return_type="unlisted", url="https://example.com/x"),
        get("data", return_type="url", data="bad"),
        get("msg", red, lti_message_type="test", data="bad"),
        get("msg user", user + dialog, return_type="link", text="T"),
        get("msg missing user", "/users/999999" + dialog, return_type="link"),
        get("msg user launch", user + dialog, return_type="basic_lti", url="https://x"),
        get("no context launch", return_type="basic_lti", url="https://x"),
        get("no url launch", "/accounts/" + str(s["root"]) + dialog, return_type="basic_lti"),
        get("mail", red, return_type="basic_lti", url="mailto:test@example.com"),
        get("bad mail", red, return_type="basic_lti", url="mailto:invalid"),
        get("arrays", **{"return_type[]": "url", "url[]": "u", "lti_msg[]": "m", "lti_log[k]": "v"}),
        get("unknown logged out", who=None, return_type="unlisted"),
        get("unknown outsider", who="outsider", return_type="unlisted"),
        post("signed", s["item_path"], **s["signed_item"]),
        post("signed jwt", s["item_path"], **dict(s["signed_item"], jwt=s["item_jwt"])),
        post("signed jwt audience", s["item_path"].replace("/db", "/other"), **dict(s["signed_item"], jwt=s["item_jwt"])),
        post("signed jwt malformed", s["item_path"], **dict(s["signed_item"], jwt="bad")),
        post("signed wrong id", s["item_path"].replace("/db", "/other"), **s["signed_item"]),
        post("signed invalid", s["item_path"], **dict(s["signed_item"], url="https://other")),
        get("oauth", dialog + "/db", oauth_signature="bad", oauth_consumer_key="k11", lti_version="LTI-1p0"),
        get("oauth oembed", dialog + "/db", return_type="oembed", endpoint="e"),
        post("items", course + dialog, lti_message_type="ContentItemSelection", content_items=json.dumps(graph)),
        post("items empty", course + dialog, lti_message_type="ContentItemSelection", content_items='{"@graph":[]}'),
        post("items missing", course + dialog, lti_message_type="ContentItemSelection"),
        post("items bad message", course + dialog, lti_message_type="other"),
        post("items missing url", course + dialog, return_type="basic_lti", data=s["selection_data"]),
    ]


def settings_cases(s):
    base = f"/courses/{s['course']}/external_tools"
    def show(name, tool, extra="", who="teacher"):
        return Case("settings " + name, f"{base}/{s[tool]}{extra}", who, accept=HTML, write=True)
    return [
        show("no launch url", "domtool"), show("no url selection", "domtool", "/resource_selection?placement=course_navigation"),
        show("no url student", "domtool", who="s1"), show("no url outsider", "domtool", who="outsider"),
        show("eula parent", "atool", "/eula_launch"), show("eula complex", "size", "/eula_launch"),
        show("eula outsider", "size", "/eula_launch", "outsider"), show("eula logged out", "size", "/eula_launch", None),
        show("eula region", "region", "/eula_launch"), show("region", "region"),
        show("custom", "broken"), show("eula custom", "broken", "/eula_launch"),
        show("unknown", "unknown"), show("unknown eula", "unknown", "/eula_launch"),
        show("assignment missing", "good", "/resource_selection?placement=course_navigation&assignment_id=999999"),
        show("assignment", "good", f"/resource_selection?placement=course_navigation&assignment_id={s['assessment']}"),
        show("secure", "good", "/resource_selection?placement=course_navigation&secure_params=bad"),
        show("13 secure", "etool", "/resource_selection?placement=editor_button&secure_params=bad"),
    ]


SETS["more"] = lambda s: returns_cases(s) + settings_cases(s) + [c for c in hints_cases(s) if c.name == "hint parent"]

def report_cases(s):
    base = f"/asset_processors/{s['processor']}"
    return [
        Case(f"report {kind} {who}", path, who, accept=HTML, write=True)
        for kind, path in (("settings", base + "/launch"), ("review", f"{base}/reports/{s['review']}/launch"))
        for who in ("teacher", "s1", "outsider", None)
    ]


def session_page_cases(s):
    import json
    base = f"/courses/{s['quiz_course']}/external_tools/sessionless_launch?verifier=session"
    def page(name, param="", who="teacher", raw=None):
        case = Case("session page " + name, base + param, who, accept=HTML, write=True)
        if raw is None:
            raw = json.dumps(dict(launch_url="https://quiz.example.com/play", tool_name="Quiz", metadata=dict(tool_id=s["quiz"], launch_type="direct_link"),
                                  tool_settings=dict(custom_canvas_assignment_id=str(s["quiz_assignment"]))))
        case.launch = ("Course:external_tool:sessionless_launch:session", raw)
        return case
    return [
        page("quiz", "&new_quizzes_native_experience_sessionless=true"),
        page("quiz regular", "&new_quizzes_native_experience_sessionless=false"),
        page("no metadata", raw=json.dumps(dict(launch_url="https://quiz.example.com/play", tool_settings={}))),
        page("invalid", raw="bad"), page("outsider", who="outsider"), page("logged out", who=None),
        Case("session page token invalid", base + "&session_token=invalid", "teacher", accept=HTML, write=True),
    ]


SETS["report"] = lambda s: report_cases(s) + session_page_cases(s)
def lookup_cases(s):
    from urllib.parse import urlencode
    base = f"/courses/{s['course']}/external_tools"
    def launch(name, tool="ctool", who="teacher", action="", **opts):
        target = "retrieve" if tool is None else str(s[tool]) + action
        path = f"{base}/{target}" + ("?" + urlencode(opts) if opts else "")
        return Case("lookup " + name, path, who, accept=HTML, write=True)
    url = "https://one.example.com/launch"
    return [
        launch("show", resource_link_lookup_id=s["lookup"], parent_frame_context="123"),
        launch("show missing", resource_link_id="missing"),
        launch("ignored", "good", student_id="one", secure_params="bad", launch_token="ignored"),
        launch("other host", resource_link_id=s["resource_uuid"], url=url),
        launch("retrieve", None, resource_link_lookup_uuid=s["lookup"]),
        launch("retrieve by id", None, resource_link_id=s["resource_uuid"], url=url),
        launch("legacy", None, resource_link_lookup_id=s["lookup"], parent_frame_context="abc"),
        launch("invalid", None, resource_link_id="bad", url=url),
        launch("retrieve assignment", None, url=url, assignment_id=s["assessment"]),
        launch("retrieve missing assignment", None, url=url, assignment_id="999999"),
        launch("retrieve secure", None, url=url, secure_params=s["secure_asg"]),
        launch("retrieve invalid jwt", None, url=url, secure_params="bad"),
        launch("retrieve collab", None, url=url, placement="collaboration", content_item_id=999999),
        launch("retrieve editor collab", None, url="https://request_item.example.com/launch", placement="collaboration", content_item_id=999999),
        Case("lookup account deep", f"/accounts/{s['root']}/external_tools/{s['etool']}?placement=editor_button",
             "admin", accept=HTML, write=True),
        Case("lookup invalid user url", f"/users/{s['teacher_id']}/external_tools/{s['badtool']}", "teacher", accept=HTML, write=True),
        launch("filtered", None, client_id=s["key1"], url=url),
        launch("11", None, prefer_1_1=1, url=url),
        launch("hash", None, **{"url[host]": url}),
        launch("student", None, "s1", resource_link_id=s["resource_uuid"]),
        launch("outsider", None, "outsider", resource_link_id=s["resource_uuid"]),
        launch("logged out", None, None, resource_link_id=s["resource_uuid"]),
        launch("selection", "etool", action="/resource_selection", placement="editor_button",
               context_module_id="123", parent_frame_context="123", launch_token="ignored"),
        launch("selection assignment", "etool", action="/resource_selection", placement="editor_button",
               assignment_id=s["assessment"]),
        launch("deep show", "etool", placement="editor_button"),
        launch("invalid message", "wrong"),
        launch("numeric", "numeric", action="/eula_launch"),
        launch("missing url", "missing"), launch("keyless", "keyless"),
        launch("missing url eula", "missing", action="/eula_launch"),
        launch("keyless eula", "keyless", action="/eula_launch"),
        Case("lookup 11 report", f"/asset_processors/{s['old_processor']}/launch", "teacher", accept=HTML, write=True),
    ]


SETS["lookup"] = lookup_cases
def response_cases(s):
    def dl(name, who, key, group=False, empty=False, line=False):
        prefix = f"/groups/{s['group']}" if group else f"/courses/{s['course']}"
        path = prefix + "/deep_linking_response?data=" + s[key]
        return Case("response " + name, path, who, "POST", accept=HTML, write=True,
                    form={"JWT": s["dl_empty" if empty else "dl_line" if line else "dl_jwt"]})
    return [
        dl("line only", "teacher", "dl_assignments_menu", line=True),
        Case("response invalid line", f"/courses/{s['course']}/deep_linking_response?data=" + s["dl_module"],
             "teacher", "POST", accept=HTML, write=True, form={"JWT": s["dl_invalid"]}),
        dl("line module", "teacher", "dl_module", line=True),
        dl("line existing", "teacher", "dl_existing", line=True),
        dl("line link", "teacher", "dl_link", line=True),
        dl("module existing", "teacher", "dl_existing"),
        dl("module", "teacher", "dl_module"), dl("assignment", "teacher", "dl_assign"),
        dl("custom", "teacher", "dl_editor"), dl("empty module", "teacher", "dl_module", empty=True),
        dl("student", "s1", "dl_module"), dl("logged out", None, "dl_module"),
        dl("group teacher", "teacher", "dl_asg", group=True), dl("group member", "s1", "dl_asg", group=True),
        dl("group outsider", "outsider", "dl_asg", group=True), dl("group logged out", None, "dl_asg", group=True),
    ]


SETS["response"] = response_cases
def content_item_cases(s):
    from urllib.parse import urlencode
    base = f"/courses/{s['course']}/external_tools"
    def launch(name, tool="request_item", placement="editor_button", who="teacher", action="resource_selection", **options):
        target = f"{s[tool]}/{action}" if action else str(s[tool])
        path = f"{base}/{target}?" + urlencode(dict(placement=placement, **options))
        return Case("content " + name, path, who, accept=HTML, write=True)
    return [
        launch("editor", parent_frame_context="12"), launch("course", placement="course_navigation", action=""),
        launch("show", action=""), launch("assignment", placement="assignment_selection", assignment_id=s["assessment"]),
        launch("resource", placement="resource_selection"), launch("migration", placement="migration_selection"),
        launch("collab", placement="collaboration"), launch("homework", placement="homework_submission", assignment_id=s["assessment"]),
        launch("student", who="s1"), launch("outsider", who="outsider"), launch("anonymous", who=None),
        launch("select", "select_item"), launch("response", "response_item"),
        launch("export", "select_item", export_type="bad"), launch("invalid", "select_item", **{"assignments[]": "999998"}),
        launch("modules", "select_item", **{"modules[]": s["module_id"]}),
        launch("modules and assignments", "select_item", **{"modules[]": s["module_id"], "assignments[]": s["assessment"]}),
        launch("module item", "select_item", **{"module_items[]": s["legacy_item"]}),
        launch("file", "select_item", **{"files[]": s["export_file"]}),
        launch("file invalid", "select_item", **{"files[]": 99999}),
        launch("selected", "select_item", **{"assignments[]": s["assessment"]}),
        Case("content account", f"/accounts/{s['root']}/external_tools/{s['request_item']}?placement=editor_button",
             "teacher", accept=HTML, write=True),
        Case("content retrieve", base + "/retrieve?placement=editor_button&url=https://request_item.example.com/launch",
             "teacher", accept=HTML, write=True),
    ]


SETS["content_item"] = content_item_cases
def card_cases(s):
    course = f"/courses/{s['course']}"
    out = []
    for tool in ("card11", "card13"):
        for name, uid, who, suffix in (
            ("show", s["s1_id"], "teacher", ""), ("selection", s["s1_id"], "teacher", "/resource_selection"),
            ("nonstudent", s["teacher_id"], "teacher", ""), ("missing", "999999", "teacher", ""),
            ("student", s["s1_id"], "s1", ""), ("anonymous", s["s1_id"], None, ""),
        ):
            path = f"{course}/external_tools/{s[tool]}{suffix}?placement=student_context_card&student_id={uid}"
            out.append(Case(f"card {tool} {name}", path, who, accept=HTML, write=True))
    for asg in ("assessment", "legacy_asg"):
        for who in ("teacher", "s1"):
            for action in ("", "/tool_launch", "/tool_launch?display=borderless"):
                path = f"{course}/assignments/{s[asg]}{action}"
                out.append(Case(f"tag {asg} {who} {action}", path, who, accept=HTML, write=True))
    out.append(Case("tag upgrade", f"{course}/assignments/{s['upgrade']}", "teacher", accept=HTML, write=True))
    out.append(Case("tag upgrade item", f"{course}/modules/items/{s['upgrade_item']}", "teacher", accept=HTML, write=True))
    out.append(Case("tag module", f"{course}/modules/items/{s['legacy_item']}", "teacher", accept=HTML, write=True))
    return out


SETS["card"] = card_cases
def variables_cases(s):
    out = []
    for tool in ("vars11", "vars13"):
        for who in ("teacher", "s1"):
            path = f"/courses/{s['course']}/external_tools/{s[tool]}"
            path += "?com_instructure_course_canvas_resource_type=module&com_instructure_course_canvas_resource_id=123&com_instructure_course_accept_canvas_resource_types%5B%5D=module"
            if who == "teacher":
                path += "&editor_contents=before%20selection&selection=selection"
            out.append(Case(f"vars {tool} {who}", path, who, accept=HTML, write=True))
        path = f"/accounts/{s['root']}/external_tools/{s[tool]}"
        out.append(Case(f"vars {tool} account", path, "admin", accept=HTML, write=True))
    for tool in ("vars11", "vars13"):
        for who in ("teacher", "s1"):
            path = f"/courses/{s['course']}/assignments/{s[tool + '_assignment']}"
            out.append(Case(f"vars assignment {tool} {who}", path, who, accept=HTML, write=True))
    return out


SETS["all23"] = lambda s: variables_cases(s) + SETS["w23"](s) + SETS["more"](s) + SETS["report"](s) + lookup_cases(s) + response_cases(s) + content_item_cases(s) + card_cases(s)


def regression_cases(s):
    """Earlier launches using the base seed, without links.rb."""
    return [case for group in ("show13", "item13", "acct13", "authorize", "misc", "content", "inv")
            for case in SETS[group](s)]


SETS["regression"] = regression_cases


def context_launches(s):
    for ctx, user in [(f"accounts/{s['root']}", "admin"), (f"groups/{s['group']}", "s1")]:
        path = f"/{ctx}/external_tools/"
        for name, suffix in [
            ("show", str(s["tool"])),
            ("picker", f"{s['tool']}/resource_selection"),
            ("editor", f"{s['etool']}/resource_selection?editor=1"),
            ("retrieve", "retrieve?url=https://test.example.org/launch"),
            ("bad", "retrieve"),
            ("missing", "999999"),
        ]:
            yield Case(f"{ctx} {name}", path + suffix, user, accept=HTML, write=True)
        for who in [None, "outsider"]:
            yield Case(f"{ctx} {who}", f"{path}{s['tool']}/resource_selection", who, accept=HTML, write=True)


def message_launches(s):
    for ctx, user in [(f"accounts/{s['root']}", "admin"), (f"courses/{s['course']}", "teacher")]:
        path = f"/{ctx}/lti/"
        for who in [user, "s1", None]:
            yield Case(f"register {ctx} {who}", path + "tool_proxy_registration", who, "POST",
                       form={"tool_consumer_url": "https://test.example.org/reg"}, accept=HTML, write=True)
        for suffix in [f"basic_lti_launch_request/{s['mh']}", "resource/link", "resource/bad",
                       f"tool_proxy_reregistration/{s['proxy']}"]:
            yield Case(f"message {ctx} {suffix}", path + suffix, user, accept=HTML, write=True)


# SEED_EXTRA=messages.rb
SETS["messages"] = lambda s: list(context_launches(s)) + list(message_launches(s))
