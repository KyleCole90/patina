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


SETS = {"shell": shell, "api": api, "reports": reports}
