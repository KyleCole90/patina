"""Gate 1 cases for accounts-shell. Each set takes the seed's JSON."""
from dataclasses import dataclass, field


@dataclass
class Case:
    name: str
    path: str
    who: str = None
    token: str = None
    method: str = "GET"
    accept: str = "application/json, text/javascript, */*; q=0.01"
    headers: dict = field(default_factory=dict)
    form: dict = None
    json_body: object = None
    write: bool = False
    rows: object = None


HTML = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"


def shell(s):
    """Global nav `required_permissions` on the page's context; observers."""
    c, c2, g, sub, root = s["course"], s["course2"], s["group"], s["sub"], s["root"]
    out = []
    for who in ("teacher", "student", "admin", "observer"):
        out.append(Case(f"course home {who}", f"/courses/{c}", who=who, accept=HTML))
        out.append(Case(f"courses index {who}", "/courses", who=who, accept=HTML))
    out += [
        Case("course2 home teacher-as-student", f"/courses/{c2}", who="teacher", accept=HTML),
        Case("course assignments teacher", f"/courses/{c}/assignments", who="teacher", accept=HTML),
        Case("group home student", f"/groups/{g}", who="student", accept=HTML),
        Case("group home teacher", f"/groups/{g}", who="teacher", accept=HTML),
        Case("root account admin", f"/accounts/{root}", who="admin", accept=HTML),
        Case("sub account admin", f"/accounts/{sub}", who="admin", accept=HTML),
        Case("profile settings observer", "/profile/settings", who="observer", accept=HTML),
        Case("profile settings linked", "/profile/settings", who="linked", accept=HTML),
        Case("profile settings student", "/profile/settings", who="student", accept=HTML),
        Case("calendar observer", "/calendar", who="observer", accept=HTML),
    ]
    # pages whose only context is the viewer's `user_<id>` asset
    for who in ("admin", "teacher"):
        out.append(Case(f"eportfolios index {who}", "/dashboard/eportfolios", who=who, accept=HTML))
        out.append(Case(f"notification settings {who}", "/profile/communication", who=who, accept=HTML))
    out += [

        Case("courses observer with picker cookie", "/courses", who="observer", accept=HTML,
             headers={"Cookie": "k5_observed_user_for_5=4"}),
        Case("sub_accounts edit admin", f"/accounts/{root}/sub_accounts/{sub}/edit", who="admin", accept=HTML),
        Case("sub_accounts edit logged out", f"/accounts/{root}/sub_accounts/{sub}/edit", accept=HTML),
    ]
    return out


def api(s):
    c, gone, root, sub = s["course"], s["gone"], s["root"], s["sub"]
    out = []
    # legal_information
    for who in (None, "student"):
        tag = who or "logged out"
        out += [
            Case(f"terms_of_use {tag}", "/terms_of_use", who=who, accept=HTML),
            Case(f"privacy_policy {tag}", "/privacy_policy", who=who, accept=HTML),
            Case(f"terms_of_use json {tag}", "/terms_of_use", who=who),
        ]
    # brand_configs_api
    for who in (None, "student", "admin"):
        tag = who or "logged out"
        out += [
            Case(f"brand_variables {tag}", "/api/v1/brand_variables", who=who),
            Case(f"account brand_variables {tag}", f"/api/v1/accounts/{sub}/brand_variables", who=who),
            Case(f"course brand_variables {tag}", f"/api/v1/courses/{c}/brand_variables", who=who),
        ]
    out += [
        Case("account brand_variables self", "/api/v1/accounts/self/brand_variables", who="student"),
        Case("account brand_variables missing", "/api/v1/accounts/999999/brand_variables", who="student"),
        Case("course brand_variables deleted", f"/api/v1/courses/{gone}/brand_variables", who="student"),
        Case("course brand_variables missing", "/api/v1/courses/999999/brand_variables", who="student"),
        Case("course brand_variables sis", "/api/v1/courses/sis_course_id:nope/brand_variables", who="student"),
    ]
    # app_center
    for who in (None, "student", "admin"):
        tag = who or "logged out"
        out += [
            Case(f"account app_center {tag}", f"/api/v1/accounts/{root}/app_center/apps", who=who),
            Case(f"course app_center {tag}", f"/api/v1/courses/{c}/app_center/apps", who=who),
        ]
    out.append(Case("course app_center deleted", f"/api/v1/courses/{gone}/app_center/apps", who="student"))
    # learn_platform
    lp = f"/api/v1/accounts/{root}/learn_platform"
    for who in (None, "admin"):
        tag = who or "logged out"
        out += [
            Case(f"lp products q {tag}", lp + "/products?q[search]=x", who=who),
            Case(f"lp products no q {tag}", lp + "/products", who=who, write=True, rows="SELECT count(*) FROM error_reports"),
            Case(f"lp products string q {tag}", lp + "/products?q=x", who=who, write=True),
            Case(f"lp product {tag}", lp + "/products/5", who=who),
            Case(f"lp org products {tag}", lp + "/organizations/abc/products", who=who),
            Case(f"lp custom_filters {tag}", lp + "/custom_filters?salesforce_id=1", who=who),
        ]
    return out


def reports(s):
    c, gone = s["course"], s["gone"]
    base = f"/api/v1/courses/{c}/reports/course_pace_docx"
    out = []
    for who in (None, "teacher", "admin", "student"):
        tag = who or "logged out"
        out += [
            Case(f"show own {tag}", f"{base}/{s['report']}", who=who),
            Case(f"show other {tag}", f"{base}/{s['report2']}", who=who),
            Case(f"show deleted {tag}", f"{base}/{s['report3']}", who=who),
            Case(f"last {tag}", base, who=who, write=True),
            Case(f"create {tag}", base, who=who, method="POST", write=True,
                 json_body={"parameters": {"enrollment_ids": ["1", 2], "section_ids": [{"x": 1}], "other": "x"}}),
        ]
    out += [
        Case("show missing", f"{base}/999999", who="teacher"),
        Case("show bad id", f"{base}/12abc", who="teacher"),
        Case("show deleted course", f"/api/v1/courses/{gone}/reports/course_pace_docx/{s['report']}", who="teacher"),
        Case("last other type", f"/api/v1/courses/{c}/reports/nope", who="teacher", write=True),
        Case("create bad type", f"/api/v1/courses/{c}/reports/nope", who="teacher", method="POST", write=True,
             json_body={"parameters": {}}),
        Case("create no parameters", base, who="teacher", method="POST", write=True, json_body={}),
        Case("create form", base, who="teacher", method="POST", write=True,
             form={"parameters[section_ids][]": ["3", "4"]}),
        Case("create empty parameters", base, who="admin", method="POST", write=True,
             form={"parameters[x]": "1"}),
    ]
    root = s["root"]
    for who in ("admin", "student"):
        out += [
            Case(f"alert create string {who}", f"/accounts/{root}/alerts", who=who, method="POST", write=True,
                 form={"alert": "x"}),
            Case(f"alert create list {who}", f"/accounts/{root}/alerts", who=who, method="POST", write=True,
                 form={"alert[]": ["x"]}),
            Case(f"notification create string {who}", f"/api/v1/accounts/{root}/account_notifications", who=who,
                 method="POST", write=True, form={"account_notification": "x"}),
            Case(f"notification web create list {who}", f"/accounts/{root}/account_notifications", who=who,
                 method="POST", write=True, form={"account_notification[]": ["x"]}),
            Case(f"account report string params {who}", f"/api/v1/accounts/{root}/reports/student_assignment_outcome_map_csv",
                 who=who, method="POST", write=True, form={"parameters": "x"}),
            Case(f"shared brand config list {who}", f"/api/v1/accounts/{root}/shared_brand_configs", who=who,
                 method="POST", write=True, form={"shared_brand_config[]": ["x"]}),
            Case(f"alert update string {who}", f"/accounts/{root}/alerts/999999", who=who, method="PUT", write=True,
                 form={"alert": "x"}),
        ]
    out.append(Case("course alert create student", f"/courses/{s['course']}/alerts", who="student", method="POST",
                    write=True, form={"alert": "x"}))
    out.append(Case("sis_imports huge page", f"/api/v1/accounts/{root}/sis_imports?page=99999999999999999999&per_page=50",
                    who="admin"))
    for who in (None, "teacher", "student"):
        out.append(Case(f"progress {who}", f"/api/v1/progress/{s['report_progress']}", who=who))
    for pid in s["orphans"]:
        out.append(Case(f"orphan progress {pid}", f"/api/v1/progress/{pid}", who="teacher"))
    out.append(Case("orphan progress logged out", f"/api/v1/progress/{s['orphans'][0]}"))
    return out


def w21_shell(s):
    """Wave 21 Batch 1: observer picker outside/inside course, 404/500 formats."""
    c, asg, topic, root = s["course"], s["asg"], s["topic"], s["root"]
    obs, stu1, stu2 = s["observer_id"], s["student_id"], s["student2_id"]
    ck1 = {"Cookie": f"k5_observed_user_for_{obs}={stu1}"}
    ck2 = {"Cookie": f"k5_observed_user_for_{obs}={stu2}"}
    out = [
        # Observer inside a course (cp20-rust 9 hits: assignments, grades, discussions)
        Case("observer course grades cookie1", f"/courses/{c}/grades", who="observer", accept=HTML, headers=ck1),
        Case("observer course grades cookie2", f"/courses/{c}/grades", who="observer", accept=HTML, headers=ck2),
        Case("observer course grades no cookie", f"/courses/{c}/grades", who="observer", accept=HTML),
        Case("observer course asg cookie1", f"/courses/{c}/assignments/{asg}", who="observer", accept=HTML, headers=ck1),
        Case("observer course asg cookie2", f"/courses/{c}/assignments/{asg}", who="observer", accept=HTML, headers=ck2),
        Case("observer course topic cookie1", f"/courses/{c}/discussion_topics/{topic}", who="observer", accept=HTML, headers=ck1),
        Case("observer course topic cookie2", f"/courses/{c}/discussion_topics/{topic}", who="observer", accept=HTML, headers=ck2),
        # Observer outside a course (deletes cookie1 because stu1 is first; keeps cookie2 and applies K5 nav + classic font)
        Case("observer profile cookie1", "/profile/settings", who="observer", accept=HTML, headers=ck1),
        Case("observer profile cookie2", "/profile/settings", who="observer", accept=HTML, headers=ck2),
        Case("observer profile no cookie", "/profile/settings", who="observer", accept=HTML),
        Case("observer calendar cookie1", "/calendar", who="observer", accept=HTML, headers=ck1),
        Case("observer calendar cookie2", "/calendar", who="observer", accept=HTML, headers=ck2),
        # 404 page format (cp20-proxied: non-XHR Accept: application/json and text/plain)
        Case("404 non-xhr json accept", f"/accounts/{root}/grading_schemes/999999/archive", who="admin", method="POST", accept="application/json"),
        Case("404 text/plain accept", f"/accounts/{root}/grading_schemes/999999/archive", who="admin", method="POST", accept="text/plain"),
        Case("404 xhr json", f"/accounts/{root}/grading_schemes/999999/archive", who="admin", method="POST", accept="application/json", headers={"X-Requested-With": "XMLHttpRequest"}),
        Case("404 html accept", f"/accounts/{root}/grading_schemes/999999/archive", who="admin", method="POST", accept=HTML),
    ]
    return out


def w21_csp(s):
    """Wave 21 Batch 1: javascript_csp enabled and enforced on root account."""
    c, g, root = s["course"], s["group"], s["root"]
    return [
        Case("csp root dashboard teacher", "/", who="teacher", accept=HTML),
        Case("csp root dashboard student", "/", who="student", accept=HTML),
        Case("csp course home teacher", f"/courses/{c}", who="teacher", accept=HTML),
        Case("csp account page admin", f"/accounts/{root}", who="admin", accept=HTML),
        Case("csp profile teacher", "/profile/settings", who="teacher", accept=HTML, write=True),
        Case("csp group student", "/groups/{g}".format(g=g), who="student", accept=HTML, write=True),
        Case("csp login anonymous", "/login/canvas", accept=HTML),
    ]


def w21_routes(s):
    """Wave 21 Batches 2-4: in-context 500s, sub_accounts#update, disable_post_to_sis, plugins, feeds."""
    c, c2, root, sub = s["course"], s["course2"], s["root"], s["sub"]
    gp, term_gp, topic = s["gp"], s["term_gp"], s["topic"]
    act_u, del_u = s["active_enr_uuid"], s["deleted_enr_uuid"]
    out = [
        # In-context HTML/JSON/text 500s
        Case("500 account alert html", f"/accounts/{root}/alerts", who="admin", method="POST", accept=HTML, form={"alert": "x"}, write=True),
        Case("500 account alert json accept", f"/accounts/{root}/alerts", who="admin", method="POST", accept="application/json", form={"alert": "x"}, write=True),
        Case("500 account alert text accept", f"/accounts/{root}/alerts", who="admin", method="POST", accept="text/plain", form={"alert": "x"}, write=True),
        Case("500 account alert xhr", f"/accounts/{root}/alerts", who="admin", method="POST", accept="application/json", headers={"X-Requested-With": "XMLHttpRequest"}, form={"alert": "x"}, write=True),
        Case("500 course alert html", f"/courses/{c}/alerts", who="teacher", method="POST", accept=HTML, form={"alert": "x"}, write=True),
        Case("500 course alert text accept", f"/courses/{c}/alerts", who="teacher", method="POST", accept="text/plain", form={"alert": "x"}, write=True),
        # sub_accounts#update
        Case("sub_account update name put", f"/accounts/{root}/sub_accounts/{sub}", who="admin", method="PUT", json_body={"account": {"name": "Renamed Sub"}}, write=True),
        Case("sub_account update name patch", f"/accounts/{root}/sub_accounts/{sub}", who="admin", method="PATCH", json_body={"account": {"name": "Patched Sub", "parent_account_id": 9999}}, write=True),
        Case("sub_account update blank name", f"/accounts/{root}/sub_accounts/{sub}", who="admin", method="PUT", json_body={"account": {"name": ""}}, write=True),
        Case("sub_account update quota", f"/accounts/{root}/sub_accounts/{sub}", who="admin", method="PUT", json_body={"account": {"default_storage_quota_mb": 250, "default_group_storage_quota_mb": 80}}, write=True),
        Case("sub_account update missing", f"/accounts/{root}/sub_accounts/999999", who="admin", method="PUT", json_body={"account": {"name": "X"}}, write=True),
        Case("sub_account update no account key", f"/accounts/{root}/sub_accounts/{sub}", who="admin", method="PUT", json_body={}, write=True),
        Case("sub_account update unauth student", f"/accounts/{root}/sub_accounts/{sub}", who="student", method="PUT", json_body={"account": {"name": "X"}}, write=True),
        Case("sub_account update logged out", f"/accounts/{root}/sub_accounts/{sub}", method="PUT", json_body={"account": {"name": "X"}}, write=True),
        # disable_post_to_sis
        Case("disable_post_to_sis all", f"/api/sis/courses/{c}/disable_post_to_sis", who="teacher", method="PUT", write=True),
        Case("disable_post_to_sis course gp", f"/api/sis/courses/{c}/disable_post_to_sis", who="teacher", method="PUT", form={"grading_period_id": str(gp)}, write=True),
        Case("disable_post_to_sis term gp", f"/api/sis/courses/{c2}/disable_post_to_sis", who="teacher", method="PUT", form={"grading_period_id": str(term_gp)}, write=True),
        Case("disable_post_to_sis bad gp", f"/api/sis/courses/{c}/disable_post_to_sis", who="teacher", method="PUT", form={"grading_period_id": "99999"}, write=True),
        Case("disable_post_to_sis unauth student", f"/api/sis/courses/{c}/disable_post_to_sis", who="student", method="PUT", write=True),
        Case("disable_post_to_sis logged out", f"/api/sis/courses/{c}/disable_post_to_sis", method="PUT", write=True),
        Case("disable_post_to_sis missing course", "/api/sis/courses/999999/disable_post_to_sis", who="teacher", method="PUT", write=True),
        # plugins
        Case("plugins index admin", "/plugins", who="admin", accept=HTML),
        Case("plugins index student", "/plugins", who="student", accept=HTML),
        Case("plugins index logged out", "/plugins", accept=HTML),
        Case("plugins show api canvadocs admin", "/api/v1/plugins/canvadocs", who="admin"),
        Case("plugins show api unknown admin", "/api/v1/plugins/nope_plugin", who="admin"),
        Case("plugins show api student", "/api/v1/plugins/canvadocs", who="student"),
        Case("plugins show api logged out", "/api/v1/plugins/canvadocs"),
        Case("plugins show html canvadocs admin", "/plugins/canvadocs", who="admin", accept=HTML),
        Case("plugins show html unknown admin", "/plugins/nope_plugin", who="admin", accept=HTML),
        Case("plugins show html student", "/plugins/canvadocs", who="student", accept=HTML),
        Case("plugins update api canvadocs", "/api/v1/plugins/canvadocs", who="admin", method="PUT", json_body={"plugin_setting": {"disabled": False}, "settings": {"api_key": "k1", "base_url": "https://example.com"}}, write=True),
        Case("plugins update api unknown", "/api/v1/plugins/nope_plugin", who="admin", method="PUT", json_body={"plugin_setting": {"disabled": False}}, write=True),
        Case("plugins update api student", "/api/v1/plugins/canvadocs", who="student", method="PUT", json_body={"plugin_setting": {"disabled": False}}, write=True),
        Case("plugins update html canvadocs put", "/plugins/canvadocs", who="admin", method="PUT", accept=HTML, form={"plugin_setting[disabled]": "1"}, write=True),
        Case("plugins update html canvadocs patch", "/plugins/canvadocs", who="admin", method="PATCH", accept=HTML, form={"plugin_setting[disabled]": "0", "settings[api_key]": "k2", "settings[base_url]": "https://example.org"}, write=True),
        Case("plugins update html unknown", "/plugins/nope_plugin", who="admin", method="PUT", accept=HTML, form={"plugin_setting[disabled]": "1"}, write=True),
        Case("plugins update html student", "/plugins/canvadocs", who="student", method="PUT", accept=HTML, form={"plugin_setting[disabled]": "1"}, write=True),
        # feeds 401/404 and bogus codes
        Case("feed topics deleted enr 401", f"/feeds/topics/{topic}/enrollment_{del_u}.atom", accept="application/atom+xml"),
        Case("feed topics missing topic 404", f"/feeds/topics/999999/enrollment_{act_u}.atom", accept="application/atom+xml"),
        Case("feed forums deleted enr", f"/feeds/forums/enrollment_{del_u}.atom", accept="application/atom+xml"),
        Case("feed courses deleted enr", f"/feeds/courses/enrollment_{del_u}.atom", accept="application/atom+xml"),
        Case("feed forums bogus code", "/feeds/forums/bogus.atom", accept="application/atom+xml"),
        Case("feed users bogus code", "/feeds/users/bogus.atom", accept="application/atom+xml"),
        Case("feed announcements bogus code", "/feeds/announcements/bogus.atom", accept="application/atom+xml"),
        Case("feed groups bogus code", "/feeds/groups/bogus.atom", accept="application/atom+xml"),
        Case("feed conversations bogus code", "/feeds/conversations/bogus.atom", accept="application/atom+xml"),
        # sis_import redirects & site_admin, web notifications ParameterMissing, sub_account show HTML errors
        Case("sis_import sub redirect html", f"/accounts/{sub}/sis_import", who="admin", accept=HTML),
        Case("sis_import sub redirect json", f"/accounts/{sub}/sis_import", who="admin", accept="application/json"),
        Case("sis_import site_admin html", "/accounts/site_admin/sis_import", who="admin", accept=HTML),
        Case("notif web missing param html", f"/accounts/{root}/account_notifications", who="admin", method="POST", accept=HTML, write=True),
        Case("sub_account show html unauth", f"/accounts/{root}/sub_accounts/{sub}", who="student", accept=HTML),
        Case("sub_account show html missing", f"/accounts/{root}/sub_accounts/999999", who="admin", accept=HTML),
    ]
    return out


def w21_sis(s):
    """Wave 21: jobs_v1, jobs_v2, sis_imports huge page, locale repeated range."""
    root = s["root"]
    return [
        Case("jobs_v1 invalid flavor", "/api/v1/jobs?flavor=bogus", who="admin"),
        Case("jobs_v1 unknown only", "/api/v1/jobs?only=bogus", who="admin"),
        Case("jobs_v1 invalid tags flavor", "/api/v1/jobs?only=tags&flavor=bogus", who="admin", write=True),
        Case("jobs_v1 invalid jobs flavor", "/api/v1/jobs?only=jobs&flavor=bogus&q=foo", who="admin", write=True),
        Case("jobs_v1 non-numeric limit", "/api/v1/jobs?only=jobs&limit=abc", who="admin", write=True),
        Case("jobs_v1 batch_update invalid action", "/api/v1/jobs/batch_update?update_action=bogus", who="admin", method="POST", write=True),
        Case("jobs_v1 batch_update hold failed", "/api/v1/jobs/batch_update?update_action=hold&flavor=failed", who="admin", method="POST", write=True),
        Case("jobs_v1 unauth html", "/jobs_v1", who="student", accept=HTML),
        Case("jobs_v2 invalid bucket grouped", "/api/v1/jobs2/bogus/by_tag", who="admin", write=True),
        Case("jobs_v2 search missing term", "/api/v1/jobs2/queued/by_tag/search", who="admin", write=True),
        Case("jobs_v2 throttle_check missing term", "/api/v1/jobs2/throttle/check", who="admin", write=True),
        Case("jobs_v2 non-numeric shard_id", "/api/v1/jobs2/running?shard_id=abc", who="admin"),
        Case("jobs_v2 huge page", "/api/v1/jobs2/running?page=99999999999999999999", who="admin"),
        Case("jobs_v2 grouped huge page", "/api/v1/jobs2/queued/by_tag?page=99999999999999999999", who="admin"),
        Case("jobs_v2 manage empty args", "/api/v1/jobs2/manage?strand=foo", who="admin", method="PUT", write=True),
        Case("sis_imports huge page", f"/api/v1/accounts/{root}/sis_imports?page=99999999999999999999&per_page=50", who="admin"),
        Case("sis_import_errors huge page", f"/api/v1/accounts/{root}/sis_import_errors?page=99999999999999999999", who="admin"),
        Case("locale repeated accept-language", "/accounts/1", who="admin", accept=HTML, headers={"Accept-Language": "en,en;q=0.5"}),
    ]


def w21_layout(s):
    """Wave 21 Batch 3: deferred_js_bundles, rce_auto_save_max_age_ms, brand favicons."""
    root = s["root"]
    return [
        Case("layout account admin", f"/accounts/{root}", who="admin", accept=HTML),
        Case("layout sub_accounts admin", f"/accounts/{root}/sub_accounts", who="admin", accept=HTML),
        Case("layout sis_import admin", f"/accounts/{root}/sis_import", who="admin", accept=HTML),
        Case("layout rce_config api", "/api/v1/services/rce_config", who="teacher"),
    ]


SETS = {
    "shell": shell, "api": api, "reports": reports,
    "w21_shell": w21_shell, "w21_csp": w21_csp, "w21_routes": w21_routes,
    "w21_sis": w21_sis, "w21_layout": w21_layout,
}
