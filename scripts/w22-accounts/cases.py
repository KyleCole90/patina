"""Gate 1 cases for w22-accounts. Each set takes the seed's JSON."""
import importlib.util
import os

_spec = importlib.util.spec_from_file_location(
    "shell_cases", os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "accounts-shell", "cases.py"))
_shell = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(_shell)
Case, HTML = _shell.Case, _shell.HTML

ATOM = "application/atom+xml,*/*"


def feeds(s):
    c, g = s["course"], s["group"]
    out = []
    for code in (f"enrollment_{s['active_enr_uuid']}", f"enrollment_{s['teacher_enr_uuid']}"):
        out.append(Case(f"announcements {code[:14]}", f"/feeds/announcements/{code}.atom", accept=ATOM))
        out.append(Case(f"courses {code[:14]}", f"/feeds/courses/{code}.atom", accept=ATOM))
        out.append(Case(f"forums {code[:14]}", f"/feeds/forums/{code}.atom", accept=ATOM))
        out.append(Case(f"topic entries {code[:14]}", f"/feeds/topics/{s['topic']}/{code}.atom", accept=ATOM))
    out.append(Case("groups membership", f"/feeds/groups/group_membership_{s['gm_uuid']}.atom", accept=ATOM))
    out.append(Case("forums membership", f"/feeds/forums/group_membership_{s['gm_uuid']}.atom", accept=ATOM))
    out.append(Case("users student", f"/feeds/users/user_{s['student_uuid']}.atom", accept=ATOM))
    out.append(Case("users teacher", f"/feeds/users/user_{s['teacher_uuid']}.atom", accept=ATOM))
    out.append(Case("conversations teacher", f"/feeds/conversations/user_{s['teacher_uuid']}.atom", accept=ATOM))
    return out


def users_term(s):
    root, sub = s["root"], s["sub"]
    out = []
    for term in ("Dup", "short", "SIS-dup", "zzz", "", "%20", "alpha%20student%40", "%25"):
        out.append(Case(f"users term {term!r}", f"/accounts/{root}/users?term={term}", who="admin"))
    out.append(Case("users term page 2", f"/accounts/{root}/users?term=e&page=2", who="admin"))
    out.append(Case("users term sub", f"/accounts/{sub}/users?term=Student", who="admin"))
    out.append(Case("users term teacher", f"/accounts/{root}/users?term=Dup", who="teacher"))
    out.append(Case("users term logged out", f"/accounts/{root}/users?term=Dup"))
    return out


def csp(s):
    root, sub, c = s["root"], s["sub"], s["course"]
    out = [
        Case("csp sub", f"/api/v1/accounts/{sub}/csp_settings", who="admin"),
        Case("csp root", f"/api/v1/accounts/{root}/csp_settings", who="admin"),
        Case("csp course", f"/api/v1/courses/{c}/csp_settings", who="admin"),
        Case("csp course teacher", f"/api/v1/courses/{c}/csp_settings", who="teacher"),
    ]
    bodies = {
        "string": "x.com", "hash ok": {"a.com": "1"}, "hash bad": {"b c": "1"},
        "mixed": [5, "ok.com", None, True, 2.5, 1e20, ["n", ["m"]], {"h": 1}, "bad dom"],
        "false": False, "int": 7, "empty": [], "good": ["Good.COM", "*.x.test"],
    }
    for name, body in bodies.items():
        out.append(Case(f"csp batch {name}", f"/api/v1/accounts/{sub}/csp_settings/domains/batch_create",
                        who="admin", method="POST", json_body={"domains": body}, write=True))
    out.append(Case("csp lock unset", f"/api/v1/accounts/{sub}/csp_settings/lock", who="admin", method="PUT",
                    json_body={"settings_locked": True}, write=True))
    out.append(Case("csp lock root", f"/api/v1/accounts/{root}/csp_settings/lock", who="admin", method="PUT",
                    json_body={"settings_locked": True}, write=True))
    return out


def progress(s):
    out = []
    for key in ("progress_mig", "progress_gc", "progress_admin", "progress_gmig"):
        for who in ("admin", "student", "outsider"):
            out.append(Case(f"progress {key} {who}", f"/api/v1/progress/{s[key]}", who=who))
    for name, msg in {"true": True, "false": False, "list": ["a", 1, None], "hash": {"k": "v#{x}"},
                      "float": 2.50, "big": 1e20, "small": 1e-05, "int": 3, "null": None}.items():
        out.append(Case(f"progress cancel {name}", f"/api/v1/progress/{s['progress_admin']}/cancel", who="admin",
                        method="POST", json_body={"message": msg}, write=True))
    return out


def flags(s):
    root, sa, c = s["root"], s["site_admin"], s["course"]
    put = lambda name, path, state: Case(name, path, who="admin", method="PUT", json_body={"state": state}, write=True)
    return [
        put("flag ada_chatbot on", f"/api/v1/accounts/{root}/features/flags/ada_chatbot", "on"),
        put("flag speedgrader course on", f"/api/v1/courses/{c}/features/flags/platform_service_speedgrader", "on"),
        put("flag mastery scales on", f"/api/v1/accounts/{root}/features/flags/account_level_mastery_scales", "on"),
        put("flag archive outcomes on", f"/api/v1/accounts/{sa}/features/flags/archive_outcomes", "on"),
        put("flag analytics on", f"/api/v1/accounts/{root}/features/flags/analytics_2", "on"),
        Case("flag horizon delete", f"/api/v1/accounts/{root}/features/flags/horizon_course_setting", who="admin",
             method="DELETE", write=True),
        Case("flag eap accept", f"/api/v1/accounts/{root}/features/early_access_program", who="admin",
             method="POST", write=True),
    ]


def accounts_api(s):
    root, sub, k5 = s["root"], s["sub"], s["k5_sub"]
    out = [
        Case("course_accounts", "/api/v1/course_accounts", who="teacher"),
        Case("course_accounts per_page 1", "/api/v1/course_accounts?per_page=1", who="admin"),
        Case("course_accounts page 2", "/api/v1/course_accounts?page=2", who="teacher"),
        Case("course_accounts page garbage", "/api/v1/course_accounts?page=bookmark:zzz", who="teacher"),
        Case("course_accounts page first", "/api/v1/course_accounts?page=first", who="teacher"),
        Case("course_accounts bookmark", "/api/v1/course_accounts?per_page=1&page=bookmark:WyJTdWIgT25lIiwzXQ", who="teacher"),
    ]
    for name, body in {"str": "x", "empty list": [], "list": [1], "int": 5, "false": False, "null": None}.items():
        out.append(Case(f"sub_accounts update {name}", f"/api/v1/accounts/{root}/sub_accounts/{sub}", who="admin",
                        method="PUT", json_body={"account": body}, write=True))
        out.append(Case(f"update_api {name}", f"/api/v1/accounts/{sub}", who="admin",
                        method="PUT", json_body={"account": body}, write=True))
    out += [
        Case("update_api parent sis missing", f"/api/v1/accounts/{sub}", who="admin", method="PUT",
             json_body={"account": {"parent_account_id": "sis_account_id:NOPE"}}, write=True),
        Case("update_api parent k5", f"/api/v1/accounts/{sub}", who="admin", method="PUT",
             json_body={"account": {"parent_account_id": str(k5)}}, write=True),
        Case("notification create str", f"/api/v1/accounts/{root}/account_notifications", who="admin",
             method="POST", json_body={"account_notification": "x"}, write=True),
        Case("notification create list", f"/api/v1/accounts/{root}/account_notifications", who="admin",
             method="POST", json_body={"account_notification": ["x"]}, write=True),
        Case("shared brand create str", f"/api/v1/accounts/{root}/shared_brand_configs", who="admin",
             method="POST", json_body={"shared_brand_config": "x"}, write=True),
    ]
    return out


def branding(s):
    sub = s["sub"]
    return [
        Case("theme_editor sub", f"/accounts/{sub}/theme_editor", who="admin", accept=HTML),
        Case("brand_configs sub", f"/accounts/{sub}/brand_configs", who="admin", accept=HTML),
        Case("brand_configs sub json", f"/accounts/{sub}/brand_configs", who="admin"),
        Case("save_to_user_session sub", f"/accounts/{sub}/brand_configs/save_to_user_session", who="admin",
             method="POST", form={"brand_config_md5": ""}, accept=HTML, write=True),
        Case("save_to_account sub", f"/accounts/{sub}/brand_configs/save_to_account", who="admin",
             method="POST", accept=HTML, write=True),
        Case("theme_editor teacher", f"/accounts/{sub}/theme_editor", who="teacher", accept=HTML),
        Case("update sub html", f"/accounts/{sub}", who="admin", method="PUT",
             form={"account[name]": "Sub Two"}, accept=HTML, write=True),
        Case("update html no account", f"/accounts/{sub}", who="admin", method="PUT",
             form={"x": "1"}, accept=HTML, write=True),
        Case("update html root no account", f"/accounts/{s['root']}", who="admin", method="PUT",
             form={"x": "1"}, accept=HTML, write=True),
        Case("update html account str", f"/accounts/{sub}", who="admin", method="PUT",
             form={"account": "x"}, accept=HTML, write=True),
        Case("audit hex non-utf8", "/api/v1/audit/course/courses/hex:sis_course_id:c3", who="admin"),
        Case("audit grade hex non-utf8", "/api/v1/audit/grade_change/courses/hex:sis_course_id:ff", who="admin"),
    ]


def horizon(s):
    """seed_b: CSP on, a horizon sub account."""
    hz, sub = s["horizon_sub"], s["sub"]
    return [
        Case("update horizon html", f"/accounts/{hz}", who="admin", method="PUT",
             form={"account[name]": "Horizon Two"}, accept=HTML, write=True),
        Case("update sub html csp", f"/accounts/{sub}", who="admin", method="PUT",
             form={"account[name]": "Sub Two"}, accept=HTML, write=True),
    ]


def confirm(s):
    j = "application/json"
    return [
        Case("confirm no channel", "/register/nosuchnonce", accept=HTML),
        Case("confirm no channel query", "/register/nosuchnonce?x=1", accept=HTML),
        Case("confirm no channel admin", "/register/nosuchnonce", who="admin", accept=HTML),
        Case("confirm no channel deprecated", "/pseudonyms/1/register/nosuchnonce", accept=HTML),
        Case("confirm no channel post json", "/register/nosuchnonce", method="POST", form={"register": "1"},
             accept=j, write=True),
        Case("confirm no channel post json admin", "/register/nosuchnonce", who="admin", method="POST",
             form={"register": "1"}, accept=j, write=True),
    ] + ([
        Case("confirm bad address", "/register/badaddresscode", accept=HTML),
        Case("confirm bad address admin", "/register/badaddresscode", who="admin", accept=HTML),
        Case("confirm bad address post json", "/register/badaddresscode", method="POST", form={"register": "1"},
             accept=j, write=True),
        Case("confirm sms", "/register/smsonlycode", accept=HTML),
        Case("confirm registered logged out", "/register/regunconfirmed", accept=HTML),
        Case("confirm registered admin", "/register/regunconfirmed", who="admin", accept=HTML),
        Case("confirm registered deprecated", "/pseudonyms/1/register/regunconfirmed", accept=HTML),
        Case("confirm registered own", "/register/regunconfirmed", who="reg", accept=HTML, write=True),
        Case("confirm registered own return_to", "/register/regunconfirmed", who="reg", accept=HTML, write=True,
             headers={"x-w22-session-from": "/register/regunconfirmed"}),
        Case("confirm registered no login", "/register/nologinunconfirmed", accept=HTML),
        Case("confirm registered query", "/register/regunconfirmed?x=1", accept=HTML),
    ] if "bad_cc_code" in s else [])


def sub_create(s):
    root, sub = s["root"], s["sub"]
    path = f"/api/v1/accounts/{root}/sub_accounts"
    c = lambda name, body, **kw: Case(name, path, who="admin", method="POST", json_body=body, write=True, **kw)
    return [
        c("create plain", {"account": {"name": "New One"}}),
        c("create under sub", {"account": {"name": "New Two", "parent_account_id": str(sub)}}),
        c("create under sub int", {"account": {"name": "New Three", "parent_account_id": sub}}),
        c("create sis id", {"account": {"name": "New Four", "sis_account_id": "new-four"}}),
        c("create no name", {"account": {"name": ""}}),
        c("create string", {"account": "x"}),
        c("create int", {"account": 5}),
        c("create float", {"account": 1.5}),
        c("create list", {"account": [1]}),
        c("create true", {"account": True}),
        c("create null", {"account": None}),
        c("create missing", {"x": 1}),
        c("create huge parent", {"account": {"name": "Huge", "parent_account_id": "99999999999999999999"}}),
        c("create neg huge parent", {"account": {"name": "Huge", "parent_account_id": "-99999999999999999999"}}),
        c("create missing parent", {"account": {"name": "Gone", "parent_account_id": "987654"}}),
        c("create parent to_i form", {"account": {"name": "ToI", "parent_account_id": f" {sub}abc"}}),
        c("create parent tilde", {"account": {"name": "Tilde", "parent_account_id": f"{sub}~1"}}),
        c("create parent null", {"account": {"name": "PNull", "parent_account_id": None}}),
        c("create parent false", {"account": {"name": "PFalse", "parent_account_id": False}}),
        c("create parent true", {"account": {"name": "PTrue", "parent_account_id": True}}),
        c("create parent list", {"account": {"name": "PList", "parent_account_id": [sub]}}),
        c("create parent float", {"account": {"name": "PFloat", "parent_account_id": float(sub)}}),
        c("create parent zero", {"account": {"name": "PZero", "parent_account_id": "0"}}),
        c("create name with cr", {"account": {"name": "Car\rriage"}}),
        Case("create string teacher", path, who="teacher", method="POST", json_body={"account": "x"}, write=True),
        Case("create string logged out", path, method="POST", json_body={"account": "x"}, write=True),
        Case("create string missing account", "/api/v1/accounts/987654/sub_accounts", who="admin", method="POST",
             json_body={"account": "x"}, write=True),
        Case("create teacher", path, who="teacher", method="POST", json_body={"account": {"name": "T"}}, write=True),
        Case("create logged out", path, method="POST", json_body={"account": {"name": "T"}}, write=True),
    ]


def sub_search(s):
    root, sub = s["root"], s["sub"]
    j = "application/json"
    p = f"/accounts/{root}/sub_accounts"
    return [
        Case("search sub json", p + "?term=sub", who="admin", accept=j),
        Case("search SUB json", p + "?term=SUB", who="admin", accept=j),
        Case("search .json", p + ".json?term=k5", who="admin", accept="*/*"),
        Case("search none json", p + "?term=zzz", who="admin", accept=j),
        Case("search empty json", p + "?term=", who="admin", accept=j),
        Case("search percent json", p + "?term=%25", who="admin", accept=j),
        Case("search include_self json", p + "?term=o&include_self=1", who="admin", accept=j),
        Case("search account name json", p + "?account[name]=one", who="admin", accept=j),
        Case("search account name over term", p + "?account[name]=k5&term=one", who="admin", accept=j),
        Case("search one html", p + "?term=k5", who="admin", accept=HTML),
        Case("search many html", p + "?term=sub", who="admin", accept=HTML),
        Case("search none html", p + "?term=zzz", who="admin", accept=HTML),
        Case("search sub context json", f"/accounts/{sub}/sub_accounts?term=o", who="admin", accept=j),
        Case("search teacher json", p + "?term=sub", who="teacher", accept=j),
        Case("search logged out json", p + "?term=sub", accept=j),
        Case("search account string", p + "?account=x", who="admin", accept=HTML),
        Case("search term list", p + "?term[]=x", who="admin", accept=j),
        Case("index html", p, who="admin", accept=HTML),
    ]



def web_update(s):
    """accounts#update: turnitin host and secret, integration keys, dashboards."""
    sub, root = s["sub"], s["root"]
    j = "application/json"

    def put(name, acct, form, who="admin", accept=HTML):
        return Case(name, f"/accounts/{acct}", who=who, method="PUT", form=form, accept=accept, write=True)

    def put_json(name, acct, body, who="admin"):
        return Case(name, f"/accounts/{acct}", who=who, method="PUT", json_body=body, accept=j, write=True)

    return [
        put("host https url", sub, {"account[turnitin_host]": "https://API.Turnitin.com/x?y=1"}),
        put("host bare", sub, {"account[turnitin_host]": " api.turnitinuk.com "}),
        put("host scheme-relative port", sub, {"account[turnitin_host]": "//h.example.com:0080/p"}),
        put("host ipv6", sub, {"account[turnitin_host]": "http://[::1]:3000/"}),
        put("host blank", sub, {"account[turnitin_host]": "  "}),
        put("host ftp invalid", sub, {"account[turnitin_host]": "ftp://x.example.com"}),
        put("host opaque invalid", sub, {"account[turnitin_host]": "http:opaque"}),
        put_json("host json", root, {"account": {"turnitin_host": "sandbox.turnitin.com"}}),
        put_json("host json false", root, {"account": {"turnitin_host": False}}),
        put_json("host json number", root, {"account": {"turnitin_host": 5}}),
        put_json("host json hash", root, {"account": {"turnitin_host": {"a": "b"}}}),
        put("secret set", sub, {"account[turnitin_shared_secret]": "s3cret pass"}),
        put("secret blank", sub, {"account[turnitin_shared_secret]": " "}),
        put_json("secret json", root, {"account": {"turnitin_shared_secret": "abc", "turnitin_account_id": "77"}}),
        put_json("secret json hash", root, {"account": {"turnitin_shared_secret": {"a": 1}}}),
        put_json("secret json number", root, {"account": {"turnitin_shared_secret": 42}}),
        put("integration keys hash", sub, {"account[external_integration_keys][foo]": "bar"}),
        put("integration keys string", sub, {"account[external_integration_keys]": "bar"}),
        put("force dashboards", root, {"account[settings][force_default_dashboard_view]": "1",
                                       "account[settings][default_dashboard_view]": "cards"}),
        put("force dashboards off", root, {"account[settings][force_default_dashboard_view]": "0"}),
        put_json("force dashboards json", sub, {"account": {"settings": {"force_default_dashboard_view": True}}}),
        put_json("json no account sub", sub, {"x": 1}),
        put_json("json no account root", root, {"x": 1}),
        put("teacher host", sub, {"account[turnitin_host]": "api.turnitin.com"}, who="teacher"),
        put("logged out secret", sub, {"account[turnitin_shared_secret]": "x"}, who=None),
    ]


def admins(s):
    """seed_au: the admin notices (New Account User, Account User Registration/Notification)."""
    sub, root = s["sub"], s["root"]

    def add(name, uid, extra=None, acct=None, who="admin"):
        form = {"user_id": str(uid)}
        form.update(extra or {})
        return Case(name, f"/api/v1/accounts/{acct or sub}/admins", who=who, method="POST", form=form, write=True)

    def web_add(name, user_list, acct=None):
        return Case(name, f"/accounts/{acct or sub}/account_users", who="admin", method="POST",
                    form={"user_list": user_list}, write=True)

    return [
        add("pre-registered with login", s["newbie_id"]),
        add("login same as email", s["same_id"]),
        add("registered", s["reg_id"]),
        add("no confirmation", s["newbie_id"], {"send_confirmation": "0"}),
        add("reactivated", s["old_id"]),
        add("already active", s["subadmin_id"]),
        add("root account", s["reg_id"], acct=root),
        add("teacher", s["reg_id"], who="teacher"),
        web_add("web existing user", "reg.ular@example.com"),
        web_add("web pre-registered", "bielogin"),
        web_add("web new user", "brand.new@example.com"),
        web_add("web reactivated", "old.admin@example.com"),
    ]


def register(s):
    """seed_reg: registering a creation_pending user with the registration notifications."""
    j = "application/json, text/javascript, */*; q=0.01"
    ok = {"register": "1", "pseudonym[password]": "asdfasdf", "user[time_zone]": "Mountain Time (US & Canada)",
          "user[subscribe_to_emails]": "1", "user[terms_of_use]": "1"}
    return [
        Case("register", f"/register/{s['reg_c1']}", method="POST", form=ok, accept=j, write=True,
             headers={"X-Canvas-Test-Forgery": "0"}),
        Case("register new login", f"/register/{s['reg_c2']}", method="POST",
             form=dict(ok, **{"pseudonym[unique_id]": "other@example.com"}), accept=j, write=True,
             headers={"X-Canvas-Test-Forgery": "0", "X-Requested-With": "XMLHttpRequest"}),
        Case("register other login", f"/register/{s['reg_c3']}", method="POST",
             form=dict(ok, **{"pseudonym[unique_id]": "threelogin"}), accept=j, write=True,
             headers={"X-Canvas-Test-Forgery": "0", "X-Requested-With": "XMLHttpRequest"}),
        # `store_location` on a logged-out page leaves `session[:return_to]`
        Case("register html return_to", f"/register/{s['reg_c1']}", method="POST", form=ok, accept=j, write=True,
             headers={"X-Canvas-Test-Forgery": "0", "x-w22-session-from": "/profile/settings"}),
        Case("register html errors", f"/register/{s['reg_c1']}", method="POST",
             form=dict(ok, **{"pseudonym[password]": "x"}), accept=j, write=True,
             headers={"X-Canvas-Test-Forgery": "0"}),
        # the form's XHR; without it Rails reads jQuery's Accept as HTML
        Case("register xhr", f"/register/{s['reg_c1']}", method="POST", form=ok, accept=j, write=True,
             headers={"X-Canvas-Test-Forgery": "0", "X-Requested-With": "XMLHttpRequest"}),
    ]

def terms(s):
    """seed_terms: the reports' term selects with active, future and past terms."""
    root, sub = s["root"], s["sub"]
    j = "application/json"
    inc = "?include[]=description_html&include[]=parameters_html"
    return [
        Case("reports_tab root", f"/accounts/{root}/reports_tab", who="admin", accept=HTML),
        Case("reports_tab sub", f"/accounts/{sub}/reports_tab", who="admin", accept=HTML),
        Case("available reports partials", f"/api/v1/accounts/{root}/reports{inc}", who="admin", accept=j),
        Case("available reports partials sub", f"/api/v1/accounts/{sub}/reports{inc}", who="admin", accept=j),
    ]


SETS = {"terms": terms, "register": register, "admins": admins, "web_update": web_update, "sub_search": sub_search, "sub_create": sub_create, "confirm": confirm, "horizon": horizon, "feeds": feeds, "users_term": users_term, "csp": csp, "progress": progress, "flags": flags,
        "accounts_api": accounts_api, "branding": branding}


def brand_preview(s):
    path = f"/accounts/{s['root']}/brand_configs"
    message = "ic-brand-Login-custom-message"
    primary = "ic-brand-primary"
    cases = []
    for label, variables in (
        ("custom text", {message: "<p>Welcome &amp; <b>hi</b>!</p>"}),
        ("control", {message: "a\x07b"}),
        ("length invalid", {message: "é" * 501}),
        ("length valid", {message: "é" * 500}),
        ("quoted", {primary: 'a " => b #{x}\\\n🖌'}),
        ("blank", {primary: "   ", message: False}),
        ("typed", {primary: [2.5, {"n": True}], "ic-link-color": 42}),
        ("nonhash", "oops"),
        ("bad textarea", {message: 10}),
        ("unrecognized", {"unknown": True}),
    ):
        cases.append(Case(label, path, who="admin", method="POST", write=True,
                          json_body={"brand_config": {"variables": variables}}))
    for label, payload in (
        ("css", {"css_overrides": "https://example.org/skin.css"}),
        ("overrides", {"brand_config": {"variables": {primary: "#abcdef"}},
                       "css_overrides": "style", "js_overrides": "js",
                       "mobile_css_overrides": "mobile", "mobile_js_overrides": "mobile-js"}),
        ("typed override", {"css_overrides": ["a", "b"]}),
        ("empty override", {"js_overrides": ""}),
    ):
        cases.append(Case(label, path, who="admin", method="POST", write=True, json_body=payload))
    for who in ("admin", "outsider", None):
        for account in ("site_admin", "root"):
            base = f"/accounts/{s[account]}/brand_configs"
            cases.append(Case(f"{account} list {who}", base, accept=HTML, who=who, write=True))
            cases.append(Case(f"{account} preview {who}", base, who=who, method="POST", write=True,
                              json_body={"brand_config": {"variables": {primary: "#abcd12"}}}))
    for md5 in ("unknown", "123", ""):
        cases.append(Case(f"select {md5}", path + "/save_to_user_session", who="admin",
                          method="POST", form={"brand_config_md5": md5}, accept=HTML, write=True))
    return cases


SETS["brand_preview"] = brand_preview


def appearance(s):
    root = f"/accounts/{s['root']}"
    sub = f"/accounts/{s['sub']}"
    sa = f"/accounts/{s['site_admin']}"
    cases = []
    for who in ("admin", "outsider", None):
        for path in (root + "/theme_editor", root + "/brand_configs", root + "/apps",
                     sub + "/apps", sa + "/apps", root + "/avatars?per_page=2&page=2",
                     "/api/v1/brand_variables", "/api/v1" + root + "/brand_variables"):
            cases.append(Case(f"{path} {who}", path, accept=HTML if path.startswith("/accounts") else "application/json",
                              who=who, write=True))
    for query in ("per_page=2", "per_page=1&page=3&avatar_state=any", "page=10&per_page=2",
                  "page=0", "avatar_state=approved&per_page=1", "avatar_state=any"):
        cases.append(Case(f"avatars {query}", root + "/avatars?" + query, accept=HTML, who="admin", write=True))
    return cases


SETS["appearance"] = appearance


def brand_parent(s):
    sub = f"/accounts/{s['sub']}"
    url = sub + "/brand_configs"
    cases = []
    for who in ("admin", "outsider", None):
        for path in (url, sub + "/theme_editor", sub + "/apps"):
            cases.append(Case(f"{path} {who}", path, who=who, accept=HTML, write=True))
        cases.append(Case(f"preview child {who}", url, who=who, method="POST", write=True,
                          json_body={"brand_config": {"variables": {"ic-brand-primary": "#fefefe"}}}))
    cases.append(Case("parent default", url + "/save_to_user_session", who="admin", method="POST",
                      accept=HTML, form={"brand_config_md5": ""}, write=True))
    for key, value in (("list", ["unknown"]), ("number", 123), ("empty list", []), ("bool", False),
                       ("object", {"a": "b"}), ("multiple", ["a", "b"])):
        cases.append(Case("md5 " + key, url + "/save_to_user_session", who="admin",
                          method="POST", write=True, json_body={"brand_config_md5": value}, accept=HTML))
    for verb in ("get", "post", "put", "unknown"):
        cases.append(Case("method " + verb, url, who="admin", method="POST", write=True,
                          form={"_method": verb}, accept=HTML))
    return cases


SETS["brand_parent"] = brand_parent


def register_inputs(s):
    path = f"/register/{s['reg_c1']}"
    taken = f"/register/{s['reg_c2']}"
    ok = {"register": "1", "pseudonym[password]": "longpassword1234", "user[terms_of_use]": "1"}
    out = [
        Case("get", path, accept=HTML, write=True),
        Case("query", path + "?b=beta&a=foo%20bar&test[]=a&test[]=b", accept=HTML, write=True),
        Case("get logged in", path, who="outsider", accept=HTML, write=True),
        Case("missing nonce", "/register/bogus", method="POST", form=ok, accept=HTML, write=True),
        Case("no register", path, method="POST", form={}, accept=HTML, write=True),
        Case("post html", path, method="POST", form=ok, accept=HTML, write=True),
        Case("post html password", path, method="POST", form=dict(ok, **{"pseudonym[password]": "x"}), accept=HTML, write=True),
    ]
    for name, url, form in (
        ("post json", path, ok),
        ("short", path, dict(ok, **{"pseudonym[password]": "x"})),
        ("missing password", path, {"register": "1"}),
        ("empty password", path, dict(ok, **{"pseudonym[password]": ""})),
        ("time zone", path, dict(ok, **{"user[time_zone]": "America/New_York"})),
        ("invalid time zone", path, dict(ok, **{"user[time_zone]": "unknown"})),
        ("subscribe", path, dict(ok, **{"user[subscribe_to_emails]": "on"})),
        ("unsubscribe", path, dict(ok, **{"user[subscribe_to_emails]": "off"})),
        ("empty subscribe", path, dict(ok, **{"user[subscribe_to_emails]": ""})),
        ("taken", taken, dict(ok, **{"pseudonym[unique_id]": "two@example.com"})),
        ("missing login", taken, ok),
        ("long login", taken, dict(ok, **{"pseudonym[unique_id]": "x" * 101})),
        ("invalid address", taken, dict(ok, **{"pseudonym[unique_id]": "a@b"})),
        ("invalid personal", path, dict(ok, **{"pseudonym[personal_email]": "invalid"})),
    ):
        out.append(Case(name, url, method="POST", form=form, accept="application/json", write=True,
                        headers={"X-Requested-With": "XMLHttpRequest"}))
    return out


SETS["register_inputs"] = register_inputs


def register_states(s):
    ok = {"register": "1", "pseudonym[password]": "longpassword1234", "user[terms_of_use]": "1"}
    out = []
    for key, who in (("channel0", "outsider"), ("channel1", "admin"), ("channel2", "student")):
        for login in (None, who, "teacher"):
            out.append(Case(f"registered {key} {login}", f"/register/{s[key]}?x=1", who=login, accept=HTML, write=True))
    for key in ("pending", "managed", "auto", "shared", "enrollment"):
        path = f"/register/{s[key]}" if key != "enrollment" else f"/register/{s['pending']}?enrollment={s['invite']}"
        out.append(Case(key, path, accept=HTML, write=True))
        out.append(Case(key + " submit", path, method="POST", form=ok, accept=HTML, write=True))
    return out


SETS["register_states"] = register_states


def updates(s):
    root, sub, dest = s["root"], s["sub"], s["k5_sub"]
    def put(name, data, account=root, who="admin", web=False, accept="application/json"):
        path = ("" if web else "/api/v1") + f"/accounts/{account}"
        return Case(name, path, who=who, method="PUT", json_body={"account": data}, accept=accept, write=True)

    out = []
    for who in ("admin", "outsider", None):
        for web in (True, False):
            out.append(put(f"services {who} web={web}", {"services": {"avatars": "0", "nonsense": True}},
                           who=who, web=web))
        out.append(Case(f"new sub {who}", f"/api/v1/accounts/{root}/sub_accounts", who=who, method="POST",
                        json_body={"account": {"name": "Test", "parent_account_id": f"0_{sub}"}}, write=True))
    for web in (True, False):
        for service in ("bad", 10, True, None, ["avatars"], {"google_drive": True}, {"avatars": "on"}):
            out.append(put(f"services {service} web={web}", {"services": service}, web=web))
    for account in (root, sub):
        for setting in ({"horizon_account": {"value": True}}, {"horizon_account": {"value": False}},
                        {"horizon_account": "1"}, {"force_default_dashboard_view": True},
                        {"force_default_dashboard_view": "1", "default_dashboard_view": "cards"}):
            out.append(put(f"settings {setting} acct={account}", {"settings": setting}, account))
    for parent in (dest, sub, root):
        out.append(put(f"move to {parent}", {"parent_account_id": parent}, sub))
    for value in ("1_0", "1__0", 1.3, 1e26, "9"*33, "9"*40, "9"*54, "9"*75):
        out.append(Case(f"parent {value}", f"/api/v1/accounts/{root}/sub_accounts", who="admin", method="POST",
                        json_body={"account": {"name": "Test", "parent_account_id": value}}, write=True))
    return out


def web_shapes(s):
    root, sub = s["root"], s["sub"]
    out = []
    for key, vals in (
        ("settings", [[], "bad", 123, False, True, None]),
        ("parent_account", [sub, "bad", None]),
        ("turnitin_shared_secret", [42, {"a": True}, ["x"], True]),
        ("external_integration_keys", ["bad", [12], True]),
        ("custom_help_links", ["bad", [], {"a": {"text": "hi", "url": "https://example.net"}}, {"1": "bad"}, {"1": 1}]),
        ("nav_menu_links", ["[]", "{}", "[1]", '[{"label":"Hi","url":"https://example.net"}]', '[{"id":1}]']),
        ("turnitin_host", ["http://[", "x y", "https://café.example.com"]),
        ("settings", [{"pronouns": "bad"}, {"pronouns": {"a": "b"}}, {"pronouns": 10}]),
    ):
        for value in vals:
            out.append(Case(f"web {key} {value}", f"/accounts/{root}", who="admin", method="PUT",
                            json_body={"account": {key: value}}, accept="application/json", write=True))
    for accept in [HTML, "application/json"]:
        out.append(Case(f"web missing template {accept}", f"/accounts/{sub}", who="admin", method="PUT",
                        form={"account[course_template_id]": "81119223"}, accept=accept, write=True))
    return out


SETS.update(updates=updates, web_shapes=web_shapes)


def account_links(s):
    import json
    def put(name, data, who="admin"):
        return Case(name, f"/accounts/{s['root']}", who=who, method="PUT",
                    json_body={"account": data}, accept="application/json", write=True)
    link = {"type": "new", "label": "New Link", "url": "https://example.com/x", "placements": {"course_nav": True}}
    out = []
    for who in ("admin", "outsider", None):
        out.append(put(f"new link {who}", {"nav_menu_links": json.dumps([link])}, who))
    for items in ([], [{"id": 1}], [{"id": "1"}, link], [dict(link, url="/faq")], [dict(link, url="//example.org")],
                  [dict(link, url="/café/")], [dict(link, url="https://é.org/")],
                  [dict(link, url="")], [dict(link, label="")], [dict(link, placements={})], [dict(link, url="ftp://example.com")],
                  [dict(link, placements={"account_nav": True, "user_nav": True})], None, "hi", {"x": "y"}):
        out.append(put("links " + str(items), {"nav_menu_links": json.dumps(items)}))
    for val in ("x", True, 1, {"key": "she/her"}, ["She/Her", "They/Them", ""]):
        out.append(put("pronouns " + str(val), {"pronouns": val}))
    for val in ("<p>See <strong>terms</strong></p>", "<div onclick='alert(1)'>Here<script>hello</script></div>"):
        out.append(put("terms " + val, {"terms_of_service": {"content": val, "terms_type": "custom"}}))
    out.append(put("extra help key", {"custom_help_links": {"0": {"invalid": True}}}))
    for val in ("ftp://example.com", "http:opaque"):
        out.append(put("host " + val, {"turnitin_host": val}))
    return out


SETS["account_links"] = account_links


def statistics(s):
    root, sub = s["root"], s["sub"]
    out = []
    for who in ("admin", "outsider", None):
        for acct in (root, sub):
            out.append(Case(f"stats {acct} {who}", f"/accounts/{acct}/statistics", who=who, accept=HTML, write=True))
        for term in ("term=one", "term[]=one", "term[key]=one", ""):
            for accept in ("application/json", HTML):
                out.append(Case(f"search {term} {who} {accept[:5]}", f"/accounts/{root}/sub_accounts?{term}",
                                who=who, accept=accept, write=True))
    return out


SETS["statistics"] = statistics


def reports(s):
    root, sub = s["root"], s["sub"]
    out = []
    for acct in (root, sub):
        for who in ("admin", "teacher", None):
            out.append(Case(f"tab {acct} {who}", f"/accounts/{acct}/reports_tab", who=who, accept=HTML, write=True))
            out.append(Case(f"reports {acct} {who}", f"/api/v1/accounts/{acct}/reports?include[]=parameters_html&include[]=description_html",
                            who=who, accept="application/json", write=True))
    for page in ("0", "1", "9999", "invalid"):
        out.append(Case(f"report page {page}", f"/api/v1/accounts/{sub}/reports/provisioning_csv?page={page}",
                        who="admin", accept="application/json", write=True))
    for name, value in (("provisioning_csv", 4), ("sis_export_csv", True), ("course_storage_csv", {})):
        out.append(Case(f"create {name}", f"/api/v1/accounts/{root}/reports/{name}", who="admin", method="POST",
                        json_body={"parameters": value}, accept="application/json", write=True))
    return out


def batch(s):
    root = s["root"]
    return [Case(f"sis {who} {accept}", f"/accounts/{root}/sis_import", who=who, accept=accept, write=True)
            for who in ("admin", "outsider", "teacher", None) for accept in (HTML, "application/json")]


SETS.update(reports=lambda s: reports(s) + batch(s), batch=batch)


def feed_edges(s):
    codes = {"enrollment": "enrollment_" + s["active_enr_uuid"], "user": "user_" + s["student_uuid"],
             "group": "group_membership_" + s["gm_uuid"], "invalid": "invalid_no_code"}
    out = []
    for action, code, suffix in (
        ("announcements", "enrollment", ""), ("groups", "group", ""), ("conversations", "user", ""),
        ("forums", "enrollment", ""), ("topics", "enrollment", str(s["topic"])), ("courses", "enrollment", ""),
        ("users", "user", ""),
    ):
        for key, ext, accept in [(k, ".atom", ATOM) for k in codes] + [(code, "", HTML), (code, ".json", "application/json"), (code, "", ATOM)]:
            out.append(Case(f"{action} {key} {ext} {accept[:8]}", f"/feeds/{action}/" + (suffix + "/" if suffix else "") + codes[key] + ext,
                            accept=accept, write=True))
    for act in ["announcements", "forums", "courses", "groups", "topics/" + str(s["topic"])]:
        for key in ["course", "group"]:
            out.append(Case(f"{act} direct {key}", f"/feeds/{act}/{key}_{s[key + '_uuid']}.atom", accept=ATOM, write=True))
    for act in ["announcements", "topics/" + str(s["topic"])]:
        out.append(Case(f"{act} RSS", f"/feeds/{act}/{codes['enrollment']}.rss", accept="application/rss+xml", write=True))
    for who in ("admin", "outsider", None):
        out.append(Case(f"topic missing {who}", f"/feeds/topics/987654321/{codes['enrollment']}.atom", who=who, accept=ATOM, write=True))
    return out


SETS["feed_edges"] = feed_edges


def feed_items(s):
    import dataclasses
    return [dataclasses.replace(c, write=True) for c in feeds(s)] + [
        c for c in feed_edges(s) if "RSS" in c.name or "direct course" in c.name
    ]


SETS["feed_items"] = feed_items


def password_reset(s):
    password = "newpassword1234"
    valid = {"pseudonym[password]": password, "pseudonym[password_confirmation]": password}
    pid = s["student_p"]
    result = []
    for label, pseudo, code, data in [
        ("ok", pid, "email", valid),
        ("ok sms", pid, "sms", valid),
        ("build", s["teacher_p"], "teacher", valid),
        ("build new", s["teacher_p"], "new", valid),
        ("only password empty", pid, "email", {"pseudonym[password]": ""}),
        ("id only array", pid, "email", {"pseudonym[id][]": pid}),
        ("expired", pid, "bad", valid),
        ("override", s["admin_p"], "email", dict(valid, **{"pseudonym[id]": pid})),
        ("override missing", pid, "email", dict(valid, **{"pseudonym[id]": "foo"})),
        ("missing", 999999, "email", valid),
        ("malformed", "bad", "email", valid),
        ("missing params", pid, "email", {}),
        ("scalar", pid, "email", {"pseudonym": "value"}),
        ("array", pid, "email", {"pseudonym[]": "value"}),
        ("missing password", pid, "email", {"pseudonym[id]": pid}),
        ("missing confirm", pid, "email", {"pseudonym[password]": password}),
        ("missing password only", pid, "email", {"pseudonym[password_confirmation]": password}),
        ("blank", pid, "email", {"pseudonym[password]": "", "pseudonym[password_confirmation]": ""}),
        ("blank confirm", pid, "email", dict(valid, **{"pseudonym[password_confirmation]": ""})),
        ("short", pid, "email", {"pseudonym[password]": "xx", "pseudonym[password_confirmation]": "xx"}),
    ]:
        for who in ([None, "admin", "outsider"] if label in ("ok", "expired", "missing") else [None]):
            result.append(Case(f"reset {label} {who}", f"/pseudonyms/{pseudo}/change_password/reset-{code}",
                               who=who, method="POST", form=data, write=True))
    return result


SETS["password_reset"] = password_reset


def plugin_settings(s):
    import pathlib
    import re
    registry = pathlib.Path(__file__).resolve().parents[2] / "crates/web/src/routes/registration/plugins_registry.rs"
    plugins = [re.search(r'id: "([^"]+)"', b).group(1)
               for b in registry.read_text().split("PluginMeta {") if "has_partial: true" in b]
    out = [Case("plugin " + name, "/plugins/" + name, who="admin", accept=HTML, write=True)
           for name in plugins + ["missing", "zip_file_importer", "canvadocs?foo=1", "canvadocs.xml"]]
    for who in ["student", None]:
        out.append(Case("plugin denied " + str(who), "/plugins/canvadocs", who=who, accept=HTML, write=True))
    for name in ["canvadocs", "google_drive", "app_center", "missing", "assignment_freezer", "i18n", "mathman"]:
        for settings in [{"settings": "bad"}, {"settings[random]": " value "}, {}]:
            out.append(Case(f"update {name} {len(settings)} {list(settings)}", f"/plugins/{name}", who="admin",
                            method="PUT", form={"plugin_setting[disabled]": "0", **settings}, write=True))
    return out


SETS["plugin_settings"] = plugin_settings


def alerts(s):
    valid = {"recipients": [":student"], "criteria": [{"criterion_type": "Interaction", "threshold": 1}], "repetition": 3}
    out = []
    path = f"/accounts/{s['root']}/alerts"
    for action, verb, target in [("create", "POST", path), ("update", "PUT", path + "/" + str(s["alert"])),
                                  ("course", "POST", f"/courses/{s['course']}/alerts")]:
        for who in ("admin", "student", None):
            out.append(Case(f"{action} alert {who}", target, who=who, method=verb, json_body={"alert": valid}, write=True))
    for k, values in [
        ("alert", [None, 1, True, "s", [], {}, False]),
        ("recipients", [None, "string", 3, {}, {"a": 2}, [":student", s["alert_role"]], [None], [[1]], [{}], ["bad"], [True]]),
        ("criteria", [None, "string", {}, {"0": valid["criteria"][0]}, ["one"], [1, valid["criteria"][0]], [None], [{}],
                      [{"threshold": "abc"}], [{"threshold": 2}], [{"threshold": -1}]]),
        ("repetition", [None, "3.1", "4hours", "abc", 2.8, True, False, [], {}, 2147483648]),
    ]:
        for v in values:
            data = v if k == "alert" else dict(valid, **{k: v})
            out.append(Case(f"alert {k} {v}", path, who="admin", method="POST", json_body={"alert": data}, write=True))
    return out


SETS["alerts"] = alerts


def sis_inputs(s):
    path = f"/accounts/{s['root']}/sis_imports"
    out = []
    for base in (path, "/api/v1" + path):
        for who in ("admin", "student", None):
            for suffix in ("", "/" + str(s["sis_batch"])):
                out.append(Case(f"read {base}{suffix} {who}", base+suffix, who=who, accept=HTML, write=True))
            out.append(Case(f"invalid import {base} {who}", base, who=who, method="POST",
                            json_body={"import_type": "bogus"}, write=True))
    for key, values in [
        ("pre_attachment", ["bad", 5, None, [], True, {}, {"name": "users.csv", "size": 5}]),
        ("attachment", ["broken", {}, 1, None, False]),
        ("diffing_data_set_identifier", ["d" * 129, "🔔" * 129, "é" * 90]),
        ("batch_mode_term_id", ["default", "current", "sis_term_id:TERM", "hex:sis_term_id:5445524d", "sis_term_id:bad", "abc"]),
    ]:
        for val in values:
            data = {key: val}
            if key in ("diffing_data_set_identifier", "batch_mode_term_id"):
                data["pre_attachment"] = {"name": "users.csv", "size": 7}
            if key == "batch_mode_term_id":
                data["batch_mode"] = True
            out.append(Case(f"create {key} {str(val)[:12]}", "/api/v1" + path, who="admin", method="POST", json_body=data, write=True))
    return out


SETS["sis_inputs"] = sis_inputs


def course_lists(s):
    path = f"/api/v1/accounts/{s['root']}/courses"
    out = [Case(f"list courses {who}", path, who=who, write=True) for who in ("student", None, "admin")]
    queries = [f"sort=a11y_{kind}_issue_count&order={direction}" for kind in ("active", "resolved") for direction in ("asc", "desc")]
    queries += ["enrollment_term_id=" + x for x in ("current", "default", "sis_term_id:TERM", "hex:sis_term_id:5445524d", "sis_integration_id:INT", "bad")]
    queries += ["copied_asset=" + x for x in ("assignment_" + str(s["assignment"]), "other_1", "page_991")]
    fields = ("course_progress", "passback_status", "favorites", "tabs", "post_manually", "html_url", "access_restricted_by_date")
    queries += ["include[]=" + x for x in fields] + ["include[]=" + "&include[]=".join(fields)]
    for q in queries:
        out.append(Case(f"list {q}", path + "?" + q, who="admin", write=True))
    return out


SETS["course_lists"] = course_lists


def announcements(s):
    path = f"/api/v1/accounts/{s['root']}/account_notifications"
    item = path + "/" + str(s["notification"])
    fields = {"subject": "New message", "message": "Read me", "start_at": "2026-04-01T00:00:00Z",
              "end_at": "2026-08-01T00:00:00Z", "send_message": False}
    out = []
    for who in ("admin", "student", "observer", None):
        out.append(Case(f"cycles {who}", f"/api/v1/accounts/{s['root']}/users/self/account_notifications", who=who, write=True))
        out.append(Case(f"announcement {who}", path, who=who, method="POST", json_body={"account_notification": fields}, write=True))
        out.append(Case(f"change {who}", item, who=who, method="PUT", json_body={"account_notification": fields}, write=True))
    for months in ("4foo", "none", 49, None, True, False, 3.4, [], {}, 2147483648):
        out.append(Case(f"cycle {months}", path, who="admin", method="POST",
                        json_body={"account_notification": dict(fields, months_in_display_cycle=months)}, write=True))
    for role in ("StudentEnrollment", "TeacherEnrollment", "ObserverEnrollment", s["student_role"]):
        out.append(Case(f"announce role {role}", path, who="admin", method="POST",
                        json_body={"account_notification": fields, "account_notification_roles": [role]}, write=True))
    return out


SETS["announcements"] = announcements


def settings(s):
    path = f"/accounts/{s['root']}/settings"
    out = [Case(f"settings {who}", path, who=who, accept=HTML, write=True) for who in ("admin", "student", None)]
    for query in ("page=0", "page=-1", "page=abc", "page=99", "page=2", "page=2&sort=z&filter=a%20b", "page[]=2", "page=02", "page=1.5"):
        out.append(Case(f"settings {query}", path + "?" + query, who="admin", accept=HTML, write=True))
    return out


SETS["settings"] = settings


def admin_edges(s):
    out = admins(s)
    path = f"/accounts/{s['sub']}/account_users"
    for who in ("admin", "teacher", None):
        out.append(Case(f"foreign login {who}", f"/api/v1/accounts/{s['root']}/admins", who=who, method="POST",
                        form={"user_id": str(s["visitor"]), "role_id": "999999"}, write=True))
        out.append(Case(f"user list {who}", path, who=who, method="POST",
                        form={"user_list": "reg.ular@example.com, old.admin@example.com"}, write=True))
    for role in (s["invalid_role"], s["course_role"], "bad", "999999"):
        out.append(Case(f"role {role}", path, who="admin", method="POST",
                        form={"user_list": "reg.ular@example.com", "role_id": str(role)}, write=True))
    for name in ("Jane Doe Smith", "Jane O'Neill", "John de la Cruz Jr.", "Alia A. B."):
        out.append(Case(f"new admin {name}", path, who="admin", method="POST",
                        form={"user_list": f"{name} <new@example.com>"}, write=True))
    return out


SETS["admin_edges"] = admin_edges


def course_reports(s):
    path = f"/api/v1/courses/{s['course']}/reports/course_pace_docx"
    roles = f"/api/v1/accounts/{s['root']}/roles"
    out = []
    for who in ("admin", "student", None):
        for suffix in ("", "/" + str(s["report"])):
            out.append(Case(f"report{suffix} {who}", path + suffix, who=who, write=True))
        out.append(Case(f"new report {who}", path, who=who, method="POST",
                        json_body={"parameters": {"section_ids": [1.5, 2]}}, write=True))
        for suffix in ("", "/" + str(s["role_id"]), "/permissions", "/permissions?search_term=learner"):
            out.append(Case(f"roles{suffix} {who}", roles + suffix, who=who, write=True))
        out.append(Case(f"page roles {who}", f"/accounts/{s['root']}/permissions", who=who, accept=HTML, write=True))
    for data in ("str", 1, True, None, [], {}, {"section_ids": {"id": "9"}}, {"enrollment_ids": [[1]]}):
        out.append(Case(f"parameters {data}", path, who="admin", method="POST", json_body={"parameters": data}, write=True))
    return out


SETS["course_reports"] = course_reports


def extra(s):
    out = []
    for who in ("admin", "student", None):
        for target in (s["student_id"], s["unregistered"], 999999):
            out.append(Case(f"confirm delete {target} {who}", f"/accounts/{s['root']}/users/{target}/delete",
                            who=who, accept=HTML, write=True))
        out.append(Case(f"nil graph {who}", f"/accounts/{s['root']}/statistics/over_time/users.csv", who=who, accept="text/csv", write=True))
        out.append(Case(f"terms {who}", f"/api/v1/accounts/{s['root']}/terms_of_service", who=who, write=True))
    for who in ("admin", "student", "teacher", "observer", "outsider", None):
        out.append(Case(f"course creation {who}", "/api/v1/course_creation_accounts", who=who, write=True))
    return out


SETS["extra"] = extra


def flag_hooks(s):
    path = f"/api/v1/accounts/{s['root']}/features/flags/"
    out = [Case(f"environment {who}", "/api/v1/features/environment", who=who, write=True)
           for who in ("teacher", "admin", "outsider", None)]
    for name, state in (("ai_experiences_v2_auth", "off"), ("course_copy_alignments", "off"),
                        ("admin_analytics", "on"), ("account_level_mastery_scales", "on"),
                        ("archive_outcomes", "on")):
        target = path if name != "archive_outcomes" else f"/api/v1/accounts/{s['site_admin']}/features/flags/"
        for who in ("admin", "student", None):
            out.append(Case(f"flag {name} {who}", target + name, who=who, method="PUT",
                            json_body={"state": state}, write=True))
            out.append(Case(f"delete {name} {who}", target + name, who=who, method="DELETE", write=True))
    return out


SETS["flag_hooks"] = flag_hooks


def job_filters(s):
    out = []
    for who in ("admin", "student", None):
        for path in ("queued?scope=account", "failed?scope=account", "running?account_id=1",
                     "future?account_id=1", "queued/by_tag?scope=account",
                     "stuck/strands?job_shard=888", "stuck/singletons?job_shard=888", "unknown"):
            out.append(Case(f"jobs {path} {who}", "/api/v1/jobs2/" + path, who=who, write=True))
        out.append(Case(f"jobs blocked {who}", "/api/v1/jobs2/manage", who=who, method="PUT",
                        json_body={"strand": "blocked", "max_concurrent": 2}, write=True))
        for raw in ("self", "00" + str(s["root"]), str(s["root"])):
            out.append(Case(f"rate limits {raw} {who}", f"/accounts/{raw}/rate_limiting_settings",
                            who=who, accept=HTML, write=True))
    return out


SETS["job_filters"] = job_filters


def progress_contexts(s):
    return [Case(f"progress {key} {who}", f"/api/v1/progress/{s[key]}", who=who, write=True)
            for key in ("file_progress", "broken_progress", "missing_progress")
            for who in ("teacher", "student", "outsider", None)]


SETS["progress_contexts"] = progress_contexts


def audit_edges(s):
    raw = s["audit_assignment"]
    out = []
    for who in ("admin", "student", None):
        for path in ("grade_change/assignments/sis_assignment_id:SIS-A", f"grade_change/assignments/{raw}",
                     "grade_change/assignments/hex:sis_assignment_id:5349532d41",
                     f"grade_change/assignments/lti_context_id:{s['audit_lti']}",
                     "grade_change/assignments/uuid:11111111-1111-1111-1111-111111111111",
                     "grade_change?assignment_id=override", "grade_change?include[]=current_grade",
                     f"grade_change/courses/{s['override_course']}?include[]=current_grade",
                     f"course/courses/{s['course']}"):
            out.append(Case(f"audit {path} {who}", "/api/v1/audit/" + path, who=who, write=True))
    return out


SETS["audit_edges"] = audit_edges


def sis_grades(s):
    out = []
    for ctx in (f"accounts/{s['root']}", f"courses/{s['course']}"):
        for who in ("admin", "teacher", "student", None):
            for suffix in ("", "?include[]=student_overrides"):
                out.append(Case(f"grades {ctx} {suffix} {who}", f"/api/sis/{ctx}/assignments{suffix}",
                                who=who, write=True))
    return out


SETS["sis_grades"] = sis_grades


def remove_users(s):
    out = []
    for key in ("student_id", "student2_id", "teacher_id", "observer_id", "no_login", "outsider_id"):
        path = f"/accounts/{s['root']}/users/{s[key]}"
        for who in ("admin", "student", None):
            out.append(Case(f"remove {key} {who}", "/api/v1" + path, method="DELETE", who=who, write=True))
            out.append(Case(f"web remove {key} {who}", path, method="DELETE", accept=HTML, who=who, write=True))
    return out


SETS["remove_users"] = remove_users


def merge_states(s):
    cases = []
    for key in ("multi", "new_user", "active", "auto"):
        for who in (None, "teacher", "outsider"):
            path = f"/register/{s[key]}"
            cases.append(Case(f"{key} chooser {who}", path, who=who, accept=HTML, write=True))
            if key in ("new_user", "active"):
                invite = s["transfer" if key == "active" else "invitation"]
                path += f"?enrollment={invite}"
                cases.append(Case(f"{key} invitation {who}", path, who=who, accept=HTML, write=True))
                if who == "outsider":
                    flag = "transfer_enrollment" if key == "active" else "confirm"
                    cases.append(Case(f"{key} transfer", path + f"&{flag}=1", who=who, accept=HTML, write=True))
                if not who and key == "new_user":
                    cases.append(Case("registration with observer", path, method="POST", form={
                        "register": "1", "pseudonym[password]": "longpassword1234", "user[terms_of_use]": "1",
                        "pseudonym[personal_email]": "another@example.org",
                    }, accept=HTML, write=True))
    cases.append(Case("new without enrollment", f"/register/{s['simple']}?confirm=1", who="outsider",
                      accept=HTML, write=True))
    return cases


SETS["merge_states"] = merge_states


def catalog(s):
    out = []
    for who in ("admin", "outsider", None):
        for path in (f"accounts/{s['root']}/app_center/apps", f"courses/{s['course']}/app_center/apps",
                     f"accounts/{s['sub']}/csp_settings", f"accounts/{s['root']}/learn_platform/products?q[search]=math"):
            out.append(Case(f"{path} {who}", f"/api/v1/{path}", who=who, write=True))
        out.append(Case(f"unicode subaccounts {who}", f"/accounts/{s['root']}/sub_accounts?term=%D0%B8", who=who,
                        accept=HTML, write=True))
        for host in ("api.turnitin.com", "https%3A%2F%2Fwww.turnitin.com%2F", "%25", ""):
            out.append(Case(f"turnitin {host} {who}", f"/accounts/{s['root']}/turnitin_confirmation?turnitin_host={host}",
                            who=who, write=True))
    for path in ("products_categories", "filters", "products/1", "organizations/1/products", "custom_filters?salesforce_id=22"):
        out.append(Case(path, f"/api/v1/accounts/{s['root']}/learn_platform/{path}", who="admin", write=True))
    return out


SETS["catalog"] = catalog
