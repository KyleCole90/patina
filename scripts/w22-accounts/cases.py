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


SETS = {"horizon": horizon, "feeds": feeds, "users_term": users_term, "csp": csp, "progress": progress, "flags": flags,
        "accounts_api": accounts_api, "branding": branding}
