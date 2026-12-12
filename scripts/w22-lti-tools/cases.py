"""Gate 1 cases for wave 22 lti-tools. Every case with a write or an
ErrorReport is a write case (full DB diff)."""
import importlib.util, os
_spec = importlib.util.spec_from_file_location(
    "fixups_cases", os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "fixups", "cases.py"))
_fx = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(_fx)
Case, HTML = _fx.Case, _fx.HTML


def devkeys_cases(s):
    k, k2, k3, d, r = s["key"], s["key2"], s["key3"], s["default_key"], s["root"]
    u = lambda i: f"/api/v1/developer_keys/{i}"
    b = lambda i: f"/api/v1/accounts/{r}/developer_keys/{i}/developer_key_account_bindings"
    W = dict(write=True)
    lookup = f"/api/v1/accounts/{r}/developer_keys/lookup_utids"
    uri = "?redirect_uris[]=https%3A%2F%2Fexample.org%2Fapp"
    return [
        Case("lookup logged out", lookup+uri, None, write=True),
        Case("lookup no access", lookup+uri, "s1", write=True),
        Case("lookup missing", lookup, "admin", write=True),
        Case("lookup URIs", lookup+uri, "admin", write=True),
        Case("lookup sources", lookup+uri+"&sources[]=manual", "admin", write=True),
        Case("update event bogus", u(k), "admin", "PUT", json_body={"developer_key": {"event": "bogus"}}, **W),
        Case("update event activate on active", u(k), "admin", "PUT", form={"developer_key[event]": "activate"}, **W),
        Case("update event number", u(k), "admin", "PUT", json_body={"developer_key": {"event": 5}}, **W),
        Case("update event null", u(k), "admin", "PUT", json_body={"developer_key": {"event": None}}, **W),
        Case("update event list", u(k), "admin", "PUT", json_body={"developer_key": {"event": ["a"]}}, **W),
        Case("update developer_key string", u(k), "admin", "PUT", form={"developer_key": "abc"}, **W),
        Case("update developer_key missing", u(k), "admin", "PUT", form={"x": "1"}, **W),
        Case("update developer_key null", u(k), "admin", "PUT", json_body={"developer_key": None}, **W),
        Case("update scopes removed tokens", u(k), "admin", "PUT",
             json_body={"developer_key": {"scopes": ["url:GET|/api/v1/courses"]}}, **W),
        Case("update scopes removed nameless key", u(k3), "admin", "PUT",
             json_body={"developer_key": {"scopes": []}}, **W),
        Case("update scopes kept", u(k), "admin", "PUT",
             json_body={"developer_key": {"scopes": ["url:GET|/api/v1/courses", "url:GET|/api/v1/users/:id"], "name": "N2"}}, **W),
        Case("update deactivate default", u(d), "sa", "PUT", json_body={"developer_key": {"event": "deactivate"}}, **W),
        Case("update deactivate + bad uri", u(k), "admin", "PUT",
             json_body={"developer_key": {"event": "deactivate", "redirect_uris": ["not a uri"]}}, **W),
        Case("update activate + bad scope", u(k2), "admin", "PUT",
             json_body={"developer_key": {"event": "activate", "scopes": ["bogus"]}}, **W),
        Case("update name true, list name dropped", u(k), "admin", "PUT",
             json_body={"developer_key": {"name": True, "notes": ["x"], "email": {"a": 1}, "scopes": "str"}}, **W),
        Case("update name false", u(k), "admin", "PUT", json_body={"developer_key": {"name": False}}, **W),
        Case("update scopes null dropped", u(k), "admin", "PUT", json_body={"developer_key": {"scopes": None, "notes": "n"}}, **W),
        Case("update redirect_uris nested list dropped", u(k), "admin", "PUT",
             json_body={"developer_key": {"redirect_uris": [["http://a.com"]], "notes": "n"}}, **W),
        Case("update teacher", u(k), "teacher", "PUT", json_body={"developer_key": {"event": "bogus"}}, **W),
        Case("update logged out", u(k), None, "PUT", json_body={"developer_key": {"event": "bogus"}}, **W),
        Case("destroy default", u(d), "sa", "DELETE", **W),
        Case("destroy teacher", u(k), "teacher", "DELETE", **W),
        Case("create developer_key string", f"/api/v1/accounts/{r}/developer_keys", "admin", "POST",
             form={"developer_key": "abc"}, **W),
        Case("create developer_key true", f"/api/v1/accounts/{r}/developer_keys", "admin", "POST",
             json_body={"developer_key": True}, **W),
        Case("create developer_key false", f"/api/v1/accounts/{r}/developer_keys", "admin", "POST",
             json_body={"developer_key": False}, **W),
        Case("create developer_key blank", f"/api/v1/accounts/{r}/developer_keys", "admin", "POST",
             form={"developer_key": " "}, **W),
        Case("create developer_key list", f"/api/v1/accounts/{r}/developer_keys", "admin", "POST",
             json_body={"developer_key": ["a"]}, **W),
        Case("create name list dropped", f"/api/v1/accounts/{r}/developer_keys", "admin", "POST",
             json_body={"developer_key": {"name": ["a"], "notes": "x"}}, **W),
        Case("create student", f"/api/v1/accounts/{r}/developer_keys", "s1", "POST",
             form={"developer_key": "abc"}, **W),
        Case("bind default off", b(d), "admin", "POST",
             form={"developer_key_account_binding[workflow_state]": "off"}, **W),
        Case("bind default on", b(d), "admin", "POST",
             form={"developer_key_account_binding[workflow_state]": "on"}, **W),
        Case("bind bogus", b(k), "admin", "POST",
             form={"developer_key_account_binding[workflow_state]": "bogus"}, **W),
        Case("bind deleted", b(k), "admin", "POST",
             form={"developer_key_account_binding[workflow_state]": "deleted"}, **W),
        Case("bind teacher", b(k), "teacher", "POST",
             form={"developer_key_account_binding[workflow_state]": "deleted"}, **W),
    ]


def tii_cases(s):
    r, sub, sub2 = s["root"], s["sub"], s["sub2"]
    base = lambda a: f"/api/v1/accounts/{a}/asset_processors/tii_migrations"
    W = dict(write=True)
    return [
        Case("tii index admin", base(r), "admin"),
        Case("tii index sub account", base(sub), "admin"),
        Case("tii index teacher", base(r), "teacher"),
        Case("tii index logged out", base(r), None),
        Case("tii index sub admin on root", base(r), "sub2_admin"),
        Case("tii create sub2", base(sub2), "admin", "POST", form={"email": "a@b.c"}, **W),
        Case("tii create sub2 no email", base(sub2), "sub2_admin", "POST", **W),
        Case("tii create root", base(r), "admin", "POST", json_body={"email": ["x"]}, **W),
        Case("tii create float", base(sub2), "admin", "POST", json_body={"email": 1.5}, **W),
        Case("tii create hash", base(sub2), "admin", "POST", json_body={"email": {"a": 1}}, **W),
        Case("tii create nested", base(sub2), "admin", "POST", json_body={"email": [["a", 1.25]]}, **W),
        Case("tii bulk hash", base(r) + "/migrate_all", "admin", "POST", json_body={"email": [{"a": 1}]}, **W),
        Case("tii create teacher", base(sub2), "teacher", "POST", **W),
        Case("tii migrate_all", base(r) + "/migrate_all", "admin", "POST", form={"email": "a@b.c"}, **W),
        Case("tii migrate_all no email", base(r) + "/migrate_all", "admin", "POST", **W),
        Case("tii migrate_all sub", base(sub) + "/migrate_all", "admin", "POST", **W),
        Case("tii migrate_all student", base(r) + "/migrate_all", "s1", "POST", **W),
    ]


def tii_off_cases(s):
    r = s["root"]
    base = f"/api/v1/accounts/{r}/asset_processors/tii_migrations"
    return [
        Case("tii off index", base, "admin", write=True),
        Case("tii off create", base, "admin", "POST", write=True),
    ]


def domain_cases(s):
    u = f"/api/v1/accounts/{s['root']}/lti_registrations/check_domain_duplicates"
    return [
        Case("domain embedded NUL", u, "admin", "GET", json_body={"domain": "a\x00b"}, write=True),
        Case("domain list", u + "?domain[]=x.example.com", "admin", write=True),
        Case("domain empty list", u + "?domain[]=", "admin", write=True),
        Case("domain hash", u + "?domain[a]=x.example.com", "admin", write=True),
        Case("domain json false", u, "admin", "GET", json_body={"domain": False}, write=True),
        Case("domain json true", u, "admin", "GET", json_body={"domain": True}, write=True),
        Case("domain json int", u, "admin", "GET", json_body={"domain": 5}, write=True),
        Case("domain json empty list", u, "admin", "GET", json_body={"domain": []}, write=True),
        Case("domain teacher", u + "?domain[]=x", "teacher", write=True),
        Case("domain logged out", u + "?domain[]=x", None, write=True),
    ]


SETS = {"domain": domain_cases, "devkeys": devkeys_cases, "tii": tii_cases, "tii_off": tii_off_cases}


def key_inputs(s):
    create = f"/api/v1/accounts/{s['root']}/developer_keys"
    update = f"/api/v1/developer_keys/{s['key']}"

    def save(name, attrs, *, new=False, who="admin"):
        return Case(name, create if new else update, who, "POST" if new else "PUT",
                    json_body={"developer_key": attrs}, write=True)

    return [
        save("create numeric attributes", {"name": 42, "notes": 0.000001, "email": -5.5,
                                            "allow_includes": 0, "require_scopes": 1}, new=True),
        save("update numeric booleans", {"visible": 0, "auto_expire_tokens": 0.0, "allow_includes": 2}),
        save("create invalid scopes", {"scopes": [True, 2, 2, "bad", False, 2.5, "2", None]}, new=True),
        save("update mixed scopes", {"scopes": [True, 1, "url:GET|/api/v1/courses"]}),
        save("create uri without scheme", {"redirect_uri": "example.com/foo"}, new=True),
        save("update spaced uris", {"redirect_uris": [" //a:0008/b ", " b/abc ", "app://callback"]}),
        save("update scalar uris", {"redirect_uris": "a  b/c\nhttps://c.d"}),
        save("update invalid uris", {"redirect_uri": "http:///a", "redirect_uris": ["https://host:bad"]}),
        save("update long uris", {"redirect_uris": ["a/" + "a" * 4090]}),
        save("update false redirect", {"redirect_uri": False}),
        save("update mixed uris", {"redirect_uris": [42, True, False, 1.5]}),
        save("update bool uris", {"redirect_uris": True}),
        save("update numeric uris", {"redirect_uris": 23}),
        save("update null uris", {"redirect_uris": None}),
        save("create null default flags", {"visible": None, "auto_expire_tokens": ""}, new=True),
        save("create null required flag", {"require_scopes": None}, new=True),
        save("update empty flag", {"visible": ""}),
        save("update name too long", {"name": "n" * 256}),
        save("create name too long", {"name": "n" * 256}, new=True),
        save("event then raise", {"event":"deactivate", "redirect_uris":None}),
        save("event then constraint", {"event":"deactivate", "visible":""}),
        save("bad input teacher", {"name": 1}, who="teacher"),
        save("bad input logged out", {"name": 1}, who=None),
    ]


SETS["key_inputs"] = key_inputs


def key_configs(s):
    path = f"/api/v1/accounts/{s['root']}/developer_keys"
    cases = [Case("config " + name, path + "?id=" + str(key), "admin", write=True)
             for name, key in s["configs"].items()]
    for name, key in s["invalid"].items():
        cases.append(Case(name, f"/api/v1/developer_keys/{key}", "admin", "PUT",
                          json_body={"developer_key": {"name": "changed"}}, write=True))
    key = s["configs"]["overlay"]
    return cases + [
        Case("binding both denied", f"/api/v1/accounts/site_admin/developer_keys/{s['default_key']}/developer_key_account_bindings",
             "teacher", "POST", json_body={"developer_key_account_binding": {"workflow_state": "on"}}, write=True),
        Case("delete registration", f"/api/v1/developer_keys/{key}", "admin", "DELETE", write=True),
        Case("delete no config", f"/api/v1/developer_keys/{s['configs']['no config']}", "admin", "DELETE", write=True),
        Case("LTI invalid scopes", f"/api/v1/developer_keys/{key}", "admin", "PUT",
             json_body={"developer_key":{"scopes":["invalid", 5, True]}}, write=True),
        Case("LTI deactivate", f"/api/v1/developer_keys/{key}", "admin", "PUT",
             json_body={"developer_key":{"event":"deactivate"}}, write=True),
        Case("config numeric prefix", path + f"?id={key}abc", "admin", write=True),
        Case("config teacher", path, "teacher", write=True),
        Case("config logged out", path, None, write=True),
        Case("config bad key", f"/api/v1/developer_keys/{key}abc", "admin", "PUT",
             json_body={"developer_key": {"name": "bad"}}, write=True),
        Case("config SIS account", "/api/v1/accounts/sis_account_id:dk-root/developer_keys?id=" + str(key),
             "admin", write=True),
    ]


SETS["key_configs"] = key_configs


def tools(s):
    api = f"/api/v1/courses/{s['course']}/"
    add = api + "external_tools"
    verify = api + "create_tool_with_verification"
    cred = dict(name="Demo", consumer_key="test", shared_secret="secret")
    attrs = dict(**cred, url="https://fresh.example/tool")

    def check(name, data, path=add, user="admin", method="POST"):
        return Case(name, path, user, method, json_body=data, write=True, accept="application/json")

    web = f"/courses/{s['course']}/external_tools"
    msg = f"/courses/{s['course']}/lti"
    account_msg = f"/accounts/{s['root']}/lti"
    edit = f"{web}/{s['legacy']}"
    h = f"/api/v1/courses/{s['horizon']}/external_tools"
    career = f"{h}/{s['career']}"
    cases = [
        Case("tool id course sis", "/api/v1/courses/sis_course_id:tools-course/external_tools", "admin", write=True),
        Case("tool id course missing", "/api/v1/courses/sis_course_id:missing/external_tools", "admin", write=True),
        Case("tool id invalid", add + "/default", "admin", write=True),
        Case("tool id overflow", add + "/" + "9"*25, "admin", write=True),
        Case("tool id xml", f"{add}/{s['legacy']}.xml", "admin", write=True),
        Case("tool id bad format", f"{add}/{s['legacy']}.bad", "admin", write=True),
        Case("tool id numeric suffix", f"{add}/{s['legacy']}xyz", "admin", write=True),
        Case("tool id json", f"{add}/{s['legacy']}.json", "admin", write=True),
        Case("message return", f"{msg}/registration_return?tool_proxy_guid={s['guid']}&status=ok&lti_msg=x%3Cy", "admin", accept=HTML, write=True),
        Case("message empty", f"{account_msg}/registration_return", "admin", accept=HTML, write=True),
        Case("message error", f"{msg}/registration_return?lti_errormsg=Error&lti_msg=no", "s1", accept=HTML, write=True),
        Case("message guest", f"{msg}/registration_return", None, accept=HTML, write=True),
        Case("message link", f"{msg}/resource/missing", "admin", accept=HTML, write=True),
        Case("message handler", f"{account_msg}/basic_lti_launch_request/98765432", "admin", accept=HTML, write=True),
        Case("message proxy", f"{msg}/tool_proxy_reregistration/{s['proxy']}", "admin", accept=HTML, write=True),
        Case("message denied", f"{msg}/tool_proxy_registration", "s1", "POST", form={"tool_consumer_url":"ftp://test"}, accept=HTML, write=True),
        Case("message scheme", f"{msg}/tool_proxy_registration", "admin", "POST", form={"tool_consumer_url":"ftp://test"}, accept=HTML, write=True),
        Case("web HTML", web, "admin", accept=HTML, write=True),
        Case("web HTML guest", web, None, accept=HTML, write=True),
        Case("web HTML update", edit, "admin", "PUT", json_body={"name":"Web"}, accept=HTML, write=True),
        Case("web HTML delete", edit, "admin", "DELETE", accept=HTML, write=True),
        check("web rename", {"name":"Web"}, edit, method="PUT"),
        check("web empty", {}, edit, method="PUT"),
        check("web description", {"description":"Hello"}, edit, method="PUT"),
        check("web attrs", dict(attrs, description="Details", custom_fields={"a":"v"}), edit, method="PUT"),
        check("web placement", {"course_navigation":{"enabled":True}, "url":"https://www.example.com/web"}, edit, method="PUT"),
        check("web privacy", {"privacy_level":"public", "not_selectable":True}, edit, method="PUT"),
        check("duration create",dict(attrs, estimated_duration_attributes={"minutes":35}),h),
        check("duration update",{"estimated_duration_attributes":{"id":s["duration"],"minutes":33}},career,method="PUT"),
        check("duration replace",{"estimated_duration_attributes":{"minutes":33}},career,method="PUT"),
        check("duration remove",{"estimated_duration_attributes":{"id":s["duration"],"_destroy":True}},career,method="PUT"),
        check("duration invalid",{"estimated_duration_attributes":{"id":-5}},career,method="PUT"),
        check("duration ignored",dict(attrs, estimated_duration_attributes={"minutes":35})),
        check("duration malformed",dict(attrs, estimated_duration_attributes={"minutes":"abc"}),h),
        check("duration empty",dict(attrs, estimated_duration_attributes={}),h),
        check("duration unknown",dict(attrs, estimated_duration_attributes={"foo":5}),h),
        check("logged out", attrs, user=None),
        check("student", attrs, user="s1"),
        check("verification logged out", attrs, verify, None),
        check("verification student", attrs, verify, "s1"),
        check("verify app center unavailable", dict(cred, app_center_id="1", config_settings={"domain": "example.org"}), verify),
        check("verify long", dict(cred, name="x"*270, consumer_key="k"*2049), verify),
        check("verify bool", dict(name=False, consumer_key=True, shared_secret=False), verify),
        check("verify list", dict(name=[], consumer_key=["k"], shared_secret=["s"]), verify),
        check("verify hash", dict(name={}, consumer_key={"k":1}, shared_secret={"s":True}), verify),
        check("verify floats", dict(name=1.7, consumer_key=0.1, shared_secret=7.3), verify),
        check("missing client", dict(client_id="99999999")),
        check("disabled client", dict(client_id=s["key"])),
        check("install migration", dict(client_id=s["dk"]), f"/api/v1/courses/{s['upgrade']}/external_tools"),
        check("install registration", dict(client_id=s["dk"])),
        check("registration duplicate", dict(client_id=s["dk"], external_tool={"verify_uniqueness": True})),
        check("update modern", {"name":"New tool"}, f"{add}/{s['modern']}", method="PUT"),
        check("create duplicate", {"external_tool": dict(cred, verify_uniqueness="1", url="https://example.org/launch")}),
        check("create duplicate top level", dict(attrs, verify_uniqueness="1")),
        check("create unique", {"external_tool": dict(attrs, verify_uniqueness="1")}),
        check("create invalid reply", dict(attrs, message_settings="invalid")),
        check("create message invalid entry", dict(attrs, message_settings=[1])),
        check("create message null entry", dict(attrs, message_settings=[None])),
        check("create empty message", dict(attrs, message_settings={})),
        check("create estimated duration", dict(attrs, estimated_duration_attributes={"duration": 5})),
        check("create long", dict(attrs, name="x"*270, consumer_key="k"*2049)),
        check("create domain long", dict(attrs, domain="d"*255)),
        check("create missing XML", dict(cred, config_type="by_xml")),
        check("create missing URL", dict(cred, config_type="by_url")),
        check("create bad URL", dict(cred, config_type="by_url", config_url="nourl")),
        check("create bad XML", dict(cred, config_type="by_xml", config_xml="<bad/>")),
        check("create XML string", dict(cred, config_type="by_xml", config_xml="invalid")),
        check("update estimated duration", {"estimated_duration_attributes": {"duration": 5}}, f"{add}/{s['legacy']}", method="PUT"),
        check("update missing XML", dict(config_type="by_xml"), f"{add}/{s['legacy']}", method="PUT"),
    ]
    def xml(extra=""):
        return ("<cartridge_basiclti_link xmlns='http://www.imsglobal.org/xsd/imslticc_v1p0' "
                "xmlns:blti='http://www.imsglobal.org/xsd/imsbasiclti_v1p0' xmlns:lticm='http://www.imsglobal.org/xsd/imslticm_v1p0'>"
                "<blti:title> Sample app </blti:title><blti:description> Description </blti:description>"
                "<blti:launch_url>http://app.example.org/start</blti:launch_url>"
                "<blti:secure_launch_url>https://app.example.org/secure</blti:secure_launch_url>"
                "<blti:custom><lticm:property name='color'>blue</lticm:property></blti:custom>"
                f"{extra}</cartridge_basiclti_link>")
    extensions = ("<blti:extensions platform='canvas.instructure.com'>"
                  "<lticm:property name='privacy_level'>public</lticm:property>"
                  "<lticm:property name='tool_id'>demo</lticm:property>"
                  "<lticm:options name='course_navigation'><lticm:property name='enabled'>true</lticm:property>"
                  "<lticm:property name='text'>Launch</lticm:property></lticm:options></blti:extensions>"
                  "<blti:icon>https://app.example.org/icon</blti:icon>")
    cases += [
        check("XML basic", dict(config_type="by_xml", config_xml=xml())),
        check("XML supplied credentials", dict(cred, config_type="by_xml", config_xml=xml(extensions))),
        check("XML bad ampersand", dict(cred, config_type="by_xml", config_xml=xml().replace("/secure", "/secure?a=1b=2"))),
        check("XML update", dict(config_type="by_xml", config_xml=xml(extensions)), f"{add}/{s['legacy']}", method="PUT"),
        check("invalid config URL", dict(cred, config_type="by_url", config_url="not://somewhere")),
    ]
    group = f"/groups/{s['group']}/external_tools"
    cases += [
        check("group logged out", attrs, group, None),
        check("group student", attrs, group, "s1"),
        check("group admin", attrs, group),
        check("group update", attrs, f"{group}/{s['legacy']}", method="PUT"),
        check("group delete", {}, f"{group}/{s['legacy']}", method="DELETE"),
    ]
    for path in ["lti_apps", "lti_apps/launch_definitions"]:
        for page in ["first", "1", "2", "random", "bookmark:bad"]:
            cases.append(Case(f"{path} page {page}", f"{api}{path}?page={page}", "admin", write=True))
    for q in ["placements=course_navigation", "placements=bad", "placements[a]=x", "placements[]=course_navigation"]:
        cases.append(Case(f"placements {q}", f"{api}lti_apps/launch_definitions?{q}", "admin", write=True))
    return cases


SETS["tools"] = tools

def progress(s):
    def case(n, user="admin", context="courses"):
        ctx = s["course"] if context == "courses" else s["root"]
        path = f"/api/v1/{context}/{ctx}/external_tools/{s['migrations'][n]}/migration_info"
        return Case(f"progress {context} {n} {user}", path, user, write=True)
    return [case(0, None), case(0, "s1"), case(1, context="accounts")] + [case(i) for i in range(len(s["migrations"]))]


SETS["progress"] = progress


def membership(s):
    import base64, hashlib, hmac, urllib.parse, uuid

    c = f"/api/lti/courses/{s['course']}/membership_service"
    g = f"/api/lti/groups/{s['group']}/membership_service"
    groups = urllib.parse.urlencode({"role": s["role"]})

    def signed(path, secret, method="GET"):
        params = {"oauth_consumer_key": "membership-test", "oauth_signature_method": "HMAC-SHA1",
                  "oauth_nonce": uuid.uuid4().hex, "oauth_timestamp": "1777896000", "oauth_version": "1.0"}
        escape = lambda text: urllib.parse.quote(text, safe="")
        base = "&".join([method, escape("http://www.example.com" + path), escape(urllib.parse.urlencode(sorted(params.items())))])
        params["oauth_signature"] = base64.b64encode(hmac.new((secret + "&").encode(), base.encode(), hashlib.sha1).digest()).decode()
        return {"Authorization": "OAuth " + ", ".join(f'{k}="{escape(v)}"' for k, v in params.items())}

    def event(kind, token, data):
        path = f"/api/lti/v1/{kind}/{s[token]}"
        return Case(f"analytics {kind} {token}", path, None, "POST", json_body=data,
                    headers=signed(path, "test-secret", "POST"), write=True)
    return [
        event("xapi", "missing_course", {}),
        event("caliper", "missing_user", {}),
        event("xapi", "analytics", {"result":{"duration":"PT15S"}, "object":{"id":"https://example.org"}}),
        event("caliper", "analytics", {"@type":"http://purl.imsglobal.org/caliper/v1/ViewEvent", "duration":"PT1M"}),
        Case("course logged out", c, None, write=True),
        Case("course outsider", c, "outsider", write=True),
        Case("course teacher", c, "teacher", write=True),
        Case("course student", c, "s1", write=True),
        Case("course admin first", c + "?per_page=1", "admin", write=True),
        Case("course admin next", c + "?per_page=1&page=2", "admin", write=True),
        Case("course groups", c + "?" + groups, "admin", write=True),
        Case("course groups first", c + "?" + groups + "&per_page=1", "admin", write=True),
        Case("group logged out", g, None, write=True),
        Case("group member", g, "s1", write=True),
        Case("group outsider", g, "outsider", write=True),
        Case("course OAuth", c, None, headers=signed(c, "test-secret"), write=True),
        Case("group OAuth", g, None, headers=signed(g, "test-secret"), write=True),
        Case("course failed OAuth", c, None, headers=signed(c, "wrong"), write=True),
    ]


SETS["membership"] = membership


def stored(s):
    def update(key, **attributes):
        return Case(f"stored {key} {next(iter(attributes))}", f"/api/v1/developer_keys/{s[key]}", "admin",
                    "PUT", json_body={"developer_key": attributes}, write=True)
    token = f"/api/lti/advantage_token?client_id={s['external']}"
    return [
        *[Case(f"malformed settings {i}", f"/api/v1/courses/{s['course']}/external_tools/{id}", "admin", write=True)
          for i, id in enumerate(s["malformed"])],
        Case("token logged out", token, None, write=True),
        Case("token forbidden", token, "admin", write=True),
        Case("token external", token, "sa", write=True),
        update("key", scopes=[]),
        update("key", name="Keep"),
        update("mixed", name="Mixed values"),
        update("mixed", scopes=[]),
        update("bad", name="Wrong type"),
        Case("stored mixed show", f"/api/v1/accounts/{s['root']}/developer_keys?id={s['mixed']}", "admin", write=True),
    ]


SETS["stored"] = stored


def assets(s):
    base = "/api/lti/asset_processors/"
    def resubmit(name, ap="ap", attempt="latest", user="teacher", student=None):
        path = f"{base}{s[ap]}/notices/{student or s['student']}/attempts/{attempt}"
        return Case(name, path, user, "POST", write=True)
    def discussion(name, assignment="disc", user="teacher"):
        path = f"{base}discussion_notices/{s[assignment]}/{s['student']}/resubmit_all"
        return Case(name, path, user, "POST", write=True)
    return [
        resubmit("asset logged out", user=None),
        resubmit("asset unauthorized", user="s1"),
        resubmit("asset missing student", student="989898"),
        resubmit("asset missing attempt", attempt=87),
        resubmit("asset history", attempt=1),
        resubmit("asset anonymous", student="anonymous:" + s["anonymous"]),
        resubmit("asset latest"),
        resubmit("asset group missing", ap="group"),
        resubmit("asset group submitter", ap="real"),
        resubmit("asset missing upload", ap="upload"),
        resubmit("asset discussion", ap="dap"),
        discussion("discussion denied", user="s1"),
        discussion("discussion wrong type", assignment="a"),
        discussion("discussion entries"),
    ]


SETS["assets"] = assets
