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
