"""Gate 1 cases for helpers-b. Each set takes the seed's JSON."""
import os
import re
from dataclasses import dataclass, field

GQL = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "crates", "web", "src", "routes", "graphql")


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


def doc(file, const):
    """A document a Rust resolver registers, so its hash matches."""
    src = open(os.path.join(GQL, file)).read()
    return re.search(r'const ' + const + r': &str = r#"(.*?)"#;', src, re.S).group(1)


def gql(name, who, file, const, variables, write=True):
    d = doc(file, const)
    op = re.search(r'(?:query|mutation)\s+(\w+)', d).group(1)
    return Case(name, "/api/graphql", who=who, method="POST", write=write,
                json_body={"operationName": op, "query": d, "variables": variables})


ES_ROWS = "SELECT enrollment_id, state, state_is_current, state_started_at, state_valid_until, restricted_access, access_is_current, lock_version FROM enrollment_states ORDER BY enrollment_id"


def es(s):
    """`EnrollmentState#ensure_current_state` on reads that find a stale row."""
    out = []
    for who in ("student", "teacher", "outsider"):
        uid = str(s[who]) if who != "outsider" else str(s["student"])
        out.append(gql(f"course work {who}", who, "ops_dashboard.rs", "DOC_USER_COURSE_WORK_PLAIN",
                       {"userId": uid, "first": 10, "includeNoDueDate": True}))
        out.append(gql(f"user courses {who}", who, "ops_dashboard.rs", "DOC_USER_COURSES_PLAIN",
                       {"userID": uid, "horizonCourses": False}))
        out.append(gql(f"recent grades {who}", who, "ops_wave6.rs", "DOC_RECENT_GRADES_PLAIN",
                       {"userId": uid, "first": 10}))
        out.append(gql(f"user groups {who}", who, "ops_wave6.rs", "DOC_USER_GROUPS_PLAIN", {"userID": uid}))
        out.append(Case(f"courses index {who}", "/courses", who=who, accept=HTML, write=True))
    out.append(Case("courses index logged out", "/courses", accept=HTML, write=True))
    out.append(gql("course work logged out", None, "ops_dashboard.rs", "DOC_USER_COURSE_WORK_PLAIN",
                   {"userId": str(s["student"]), "first": 10}))
    for c in out:
        # Rails' recalculation would leave Rust nothing stale to read
        c.write = True
        c.rows = ES_ROWS
    return out


SETS = {"es": es}


def sa(s):
    """Site Admin account pages through `AccountShell::load_or_site_admin`."""
    out = []
    pages = ["", "/users", "/admin_tools", "/permissions", "/role_overrides", "/sub_accounts", "/avatars",
             "/statistics", "/theme_editor", "/reports_tab", "/settings"]
    for page in pages:
        for acct in (str(s["sa"]), "site_admin"):
            for who in ("sa_admin", "limited", "perms", "admin", "student", None):
                if acct == "site_admin" and who not in ("sa_admin", None):
                    continue
                out.append(Case(f"{acct}{page} {who}", f"/accounts/{acct}{page}", who=who, accept=HTML))
        out.append(Case(f"root{page} admin", f"/accounts/{s['root']}{page}", who="admin", accept=HTML))
        out.append(Case(f"root{page} student", f"/accounts/{s['root']}{page}", who="student", accept=HTML))
    return out


SETS["sa"] = sa


SLM_ROWS = ("SELECT user_id, assignment_id, workflow_state, cached_due_date FROM submissions "
            "ORDER BY assignment_id, user_id")


def slm(s):
    """`update_module_item_submissions` through `modules::slm::Recompute`."""
    c, mo, mp = s["course"], s["m_over"], s["m_plain"]
    api = f"/api/v1/courses/{c}"
    out = []
    for who in ("teacher", "s1", None):
        out += [
            Case(f"add_item assignment {who}", f"/courses/{c}/modules/{mo}/items", who=who, method="POST",
                 form={"item[type]": "assignment", "item[id]": s["a_loose"]}),
            Case(f"add_item quiz {who}", f"/courses/{c}/modules/{mo}/items", who=who, method="POST",
                 form={"item[type]": "quiz", "item[id]": s["quiz"]}),
            Case(f"api create topic {who}", f"{api}/modules/{mo}/items", who=who, method="POST",
                 form={"module_item[type]": "Discussion", "module_item[content_id]": s["topic"]}),
            Case(f"api move in {who}", f"{api}/modules/{mp}/items/{s['t_plain']}", who=who, method="PUT",
                 form={"module_item[module_id]": mo}),
            Case(f"api move out {who}", f"{api}/modules/{mo}/items/{s['t_in']}", who=who, method="PUT",
                 form={"module_item[module_id]": mp}),
            Case(f"api destroy tag {who}", f"{api}/modules/{mo}/items/{s['t_in']}", who=who, method="DELETE"),
            Case(f"api duplicate {who}", f"{api}/modules/items/{s['t_in']}/duplicate", who=who, method="POST"),
            Case(f"api destroy module {who}", f"{api}/modules/{mo}", who=who, method="DELETE"),
            Case(f"reorder in {who}", f"/courses/{c}/modules/{mo}/reorder", who=who, method="POST",
                 form={"order": f"{s['t_in']},{s['t_plain2']}"}),
            Case(f"overrides bulk_update {who}", f"{api}/modules/{mo}/assignment_overrides", who=who, method="PUT",
                 json_body={"overrides": [{"student_ids": [str(s["s2"])]}]}),
        ]
    # controls: paths Rust served before, no module overrides
    out += [
        Case("control duplicate plain teacher", f"{api}/modules/items/{s['t_plain2']}/duplicate", who="teacher", method="POST"),
        Case("control destroy plain module teacher", f"{api}/modules/{mp}", who="teacher", method="DELETE"),
    ]
    pc = f"/api/v1/courses/{s['paced']}"
    for who in ("teacher", "s1"):
        out += [
            Case(f"paced item duplicate {who}", f"{pc}/modules/items/{s['pt']}/duplicate", who=who, method="POST"),
            Case(f"paced module duplicate {who}", f"{pc}/modules/{s['pm']}/duplicate", who=who, method="POST"),
        ]
    for x in out:
        x.write = True
        x.rows = SLM_ROWS
    return out


SETS["slm"] = slm
