"""Gate 1 cases for yaml-compat: routes that read the module YAML columns,
as a teacher, a student, an outsider and logged out. Cases are `write` so
the full DB diff (error_reports included) runs after each."""
from dataclasses import dataclass, field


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


SETS = {"modules": modules, "converters": converters}
