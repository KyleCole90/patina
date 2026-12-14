"""Gate 1 cases for w25-courses-home."""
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
JSON = "application/json"


def h(name, path, who, method="GET", form=None, write=None, rows=None):
    return Case(name, path, who, method=method, accept=HTML, form=form,
                write=(method != "GET") if write is None else write, rows=rows)


def j(name, path, who, method="GET", form=None, write=None, rows=None):
    return Case(name, path, who, method=method, accept=JSON, form=form,
                write=(method != "GET") if write is None else write, rows=rows)


def tabs(s):
    out = []
    for c in ["course", "k6", "nq", "k5", "home", "hz"]:
        for who in ["teacher", "student", "admin", "outsider", None]:
            out.append(j(f"tabs {c} {who}", f"/api/v1/courses/{s[c]}/tabs", who))
    for who in ["teacher", "student", "admin"]:
        out.append(j(f"tabs k5 subject {who}", f"/api/v1/courses/{s['k5']}/tabs?include[]=course_subject_tabs", who))
        out.append(j(f"course json tabs {who}", f"/api/v1/courses/{s['course']}?include[]=tabs", who))
        out.append(j(f"course json k5 tabs {who}", f"/api/v1/courses/{s['k5']}?include[]=tabs&include[]=course_subject_tabs", who))
    for who in ["teacher", "student", "student2", "admin"]:
        out.append(j(f"user tabs {who}", "/api/v1/users/self/tabs", who))
    for acct, who in [("root", "admin"), ("sub", "admin"), ("root", "sa"), ("other_root", "sa"), ("root", "teacher")]:
        out.append(j(f"account tabs {acct} {who}", f"/api/v1/accounts/{s[acct]}/tabs", who))
    out.append(j("account tabs site_admin sa", "/api/v1/accounts/site_admin/tabs", "sa"))
    for who in ["student", "teacher", "outsider"]:
        out.append(j(f"group tabs {who}", f"/api/v1/groups/{s['group']}/tabs", who))
        out.append(j(f"group json tabs {who}", f"/api/v1/groups/{s['group']}?include[]=tabs", who))
    return out


def tab_writes(s):
    out = []
    c = s["course"]
    out.append(j("tab update link shown", f"/api/v1/courses/{c}/tabs/nav_menu_link_{s['l2']}", "teacher", "PUT", {"hidden": "false"}))
    out.append(j("tab update files pos", f"/api/v1/courses/{c}/tabs/files", "teacher", "PUT", {"position": "3"}))
    out.append(j("tab update k6", f"/api/v1/courses/{s['k6']}/tabs/files", "teacher", "PUT", {"hidden": "true"}))
    out.append(j("tab update student", f"/api/v1/courses/{c}/tabs/files", "student", "PUT", {"hidden": "true"}))
    return out


def pages(s):
    out = []
    c = s["course"]
    for who in ["teacher", "admin", "student", None]:
        out.append(h(f"settings {who}", f"/courses/{c}/settings", who))
        out.append(h(f"show {who}", f"/courses/{c}", who))
    for who in ["teacher", "admin"]:
        out.append(h(f"settings nq {who}", f"/courses/{s['nq']}/settings", who))
    for who in ["admin", "teacher", "student"]:
        out.append(h(f"roster user s2 {who}", f"/courses/{c}/users/{s['student2']}", who))
    return out


def more(s):
    out = []
    c = s["course"]
    for who in ["student", "outsider"]:
        out.append(h(f"show unpub {who}", f"/courses/{s['unpub']}", who))
        out.append(h(f"show future {who}", f"/courses/{s['future']}", who))
    out.append(h("show bogus invitation outsider", f"/courses/{c}?invitation=bogus", "outsider"))
    out.append(h("show bogus invitation anon", f"/courses/{c}?invitation=bogus", None))
    for who in ["teacher", "admin", "student"]:
        out.append(j(f"courses ngc {who}", "/api/v1/courses?include[]=needs_grading_count", who))
        out.append(j(f"course ngc {who}", f"/api/v1/courses/{c}?include[]=needs_grading_count", who))
    for who in ["teacher", "student", "student2"]:
        out.append(h(f"roster user s2 avatar {who}", f"/courses/{c}/users/{s['student2']}", who))
    for who in ["student", "student2", "teacher"]:
        out.append(h(f"group roster s2 {who}", f"/groups/{s['group']}/users/{s['student2']}", who))
    enr = "SELECT id, workflow_state, completed_at IS NOT NULL FROM enrollments WHERE user_id = %d ORDER BY id" % s["outsider"]
    out.append(h("invitation reject", f"/courses/{s['inv_course']}/enrollment_invitation", "outsider", "POST",
                 {"invitation": s["inv_uuid"], "reject": "1"}, rows=enr))
    out.append(h("invitation reject bogus", f"/courses/{s['inv_course']}/enrollment_invitation", "outsider", "POST",
                 {"invitation": "nope", "reject": "1"}, rows=enr))
    out.append(j("self unenroll", f"/courses/{s['se_course']}/self_unenrollment/{s['se_uuid']}", "outsider", "POST", {}, rows=enr))
    out.append(j("self unenroll wrong uuid", f"/courses/{s['se_course']}/self_unenrollment/nope", "outsider", "POST", {}, rows=enr))
    out.append(j("self unenroll anon", f"/courses/{s['se_course']}/self_unenrollment/{s['se_uuid']}", None, "POST", {}, rows=enr))
    rows = ("SELECT id, workflow_state, due_at FROM assignment_overrides WHERE assignment_id = %d ORDER BY id; "
            "SELECT id, cached_due_date FROM submissions WHERE assignment_id = %d ORDER BY id") % (s["pasg"], s["pasg"])
    out.append(j("settings paces off", f"/api/v1/courses/{s['pc']}/settings", "teacher", "PUT",
                 {"enable_course_paces": "false"}, rows=rows))
    return out


SETS = {
    "tabs": tabs,
    "tab_writes": tab_writes,
    "pages": pages,
    "more": more,
    "all": lambda s: tabs(s) + tab_writes(s) + pages(s) + more(s),
}
