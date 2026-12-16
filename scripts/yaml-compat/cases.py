"""Gate 1 cases for yaml-compat: routes that read the module YAML columns,
as a teacher, a student, an outsider and logged out. Cases are `write` so
the full DB diff (error_reports included) runs after each."""
import base64
from dataclasses import dataclass, field
from pathlib import Path


@dataclass
class Case:
    name: str
    path: str
    who: str = None
    method: str = "GET"
    accept: str = "application/json"
    headers: dict = field(default_factory=dict)
    form: dict = None
    json_body: object = None
    write: bool = True
    rows: object = None


def modules(s):
    c, m1 = s["course"], s["m1"]
    out = []
    for who in ["teacher", "s1", "outsider", None]:
        out += [
            Case(f"api modules {who}", f"/api/v1/courses/{c}/modules?include[]=items", who),
            Case(f"api module show {who}", f"/api/v1/courses/{c}/modules/{m1}", who),
            Case(f"api items {who}", f"/api/v1/courses/{c}/modules/{m1}/items", who),
            Case(f"api item show {who}", f"/api/v1/courses/{c}/modules/{m1}/items/{s['t_a1']}", who),
            Case(f"web modules {who}", f"/courses/{c}/modules", who, accept="text/html"),
            Case(f"item redirect {who}", f"/courses/{c}/modules/items/{s['t_p']}", who, accept="text/html"),
        ]
    out += [
        Case("progressions s1", f"/courses/{c}/modules/progressions", "s1", headers={"X-Requested-With": "XMLHttpRequest"}),
        Case("api module progression s1", f"/api/v1/courses/{c}/modules/{m1}?student_id={s['s1']}", "teacher"),
    ]
    return out


def converters(s):
    c, root = s["course"], s["root"]
    out = []
    for who in ["teacher", "s1", "outsider", None]:
        out += [
            Case(f"timetable {who}", f"/api/v1/courses/{c}/calendar_events/timetable", who),
            Case(f"account settings {who}", f"/api/v1/accounts/{root}/settings", who),
        ]
    return out


def guards(s):
    doc = Path(__file__).resolve().parents[2] / "crates/web-graphql/src/routes/graphql/ops_reads/get_student_assignment.graphql"
    submission = base64.b64encode(f"Submission-{s['sid']}".encode()).decode()
    query = {
        "operationName": "GetStudentAssignment",
        "query": doc.read_text(),
        "variables": {"assignmentLid": str(s["a1"]), "submissionID": submission},
    }
    post = {"X-Canvas-Test-Forgery": "0"}
    out = []
    for who in ["admin", "teacher", "s1", "outsider", None]:
        out.append(Case(f"oak {who}", "/api/v1/users/self/features/flags/oak_for_users", who))
        if who != "teacher":
            out += [
                Case(f"masquerade {who}", f"/users/{s['s1']}/masquerade", who),
                Case(f"settings {who}", f"/api/v1/accounts/{s['root']}/settings", who),
            ]
        if who in ["s1", "outsider", None]:
            out += [
                Case(f"upload {who}", "/files_api", who, "POST", headers=post, form={"file": "x"}),
                Case(f"submission {who}", "/api/graphql", who, "POST", headers=post, json_body=query),
                Case(f"feedback {who}", "/dashboard-sidebar", who, accept="text/html",
                     headers={"X-Requested-With": "XMLHttpRequest"}),
            ]
    return out


SETS = {"modules": modules, "converters": converters, "guards": guards}
