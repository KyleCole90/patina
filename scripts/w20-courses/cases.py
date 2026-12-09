"""Gate 1 cases for w20-courses. Each set takes the seed's JSON; every set
has authorized, refused and logged-out requests."""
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
ER = "SELECT category, message, user_id, request_method FROM error_reports ORDER BY id"
WHO = ["teacher", "student", "outsider", None]


def h(name, path, who, method="GET", form=None, write=None, rows=None):
    return Case(name, path, who, method=method, accept=HTML, form=form,
                write=(method != "GET") if write is None else write, rows=rows)


def refuse(s):
    """The HTML refusals: 401 page in the course, or the login page."""
    c, sec = s["course"], s["section"]
    out = []
    for who in ["student", None]:
        out += [
            h(f"destroy {who}", f"/courses/{c}", who, "DELETE", {"event": "delete"}),
            h(f"destroy no event {who}", f"/courses/{c}", who, "DELETE", {}),
            h(f"create {who}", "/courses", who, "POST", {"course[name]": "New"}),
            h(f"update {who}", f"/courses/{c}", who, "PUT", {"course[name]": "X"}),
            h(f"sis_publish_status {who}", f"/courses/{c}/details/sis_publish", who, "GET"),
            h(f"unconclude {who}", f"/courses/{c}/unconclude", who, "POST", {}),
            h(f"link_enrollment {who}", f"/courses/{c}/link_enrollment", who, "POST", {}),
            h(f"move_enrollment {who}", f"/courses/{c}/move_enrollment/1", who, "POST", {}),
            h(f"re_send_invitations {who}", f"/courses/{c}/re_send_invitations", who, "POST", {}),
            h(f"link_validator {who}", f"/courses/{c}/link_validator", who),
            h(f"sections create {who}", f"/courses/{c}/sections", who, "POST", {"course_section[name]": "S"}),
            h(f"sections update {who}", f"/courses/{c}/sections/{sec}", who, "PUT", {"course_section[name]": "S"}),
            h(f"sections show outsider/{who}", f"/courses/{c}/sections/{sec}", "outsider" if who else None),
        ]
    out += [
        h("destroy json student", f"/courses/{c}", "student", "DELETE", {"event": "delete"}),
        Case("destroy json accept student", f"/courses/{c}", "student", method="DELETE", form={"event": "delete"}, write=True),
        h("sections update missing course", f"/courses/999999/sections/{sec}", None, "PUT", {"course_section[name]": "S"}),
    ]
    return out


def sections(s):
    c, sec = s["course"], s["section"]
    rows = f"SELECT id, name, start_at, end_at, workflow_state FROM course_sections WHERE course_id = {c} ORDER BY id"
    return [
        h("sections create teacher", f"/courses/{c}/sections", "teacher", "POST", {"course_section[name]": "New S"}, rows=rows),
        h("sections create teacher no params", f"/courses/{c}/sections", "teacher", "POST", {}, rows=rows),
        h("sections create teacher empty name", f"/courses/{c}/sections", "teacher", "POST", {"course_section[name]": ""}, rows=rows),
        h("sections create teacher bad dates", f"/courses/{c}/sections", "teacher", "POST",
          {"course_section[name]": "D", "course_section[start_at]": "2026-05-10", "course_section[end_at]": "2026-05-01"}, rows=rows),
        Case("sections create json teacher", f"/courses/{c}/sections", "teacher", method="POST", write=True,
             form={"course_section[name]": "J"}, rows=rows),
        Case("sections create json empty name", f"/courses/{c}/sections", "teacher", method="POST", write=True,
             form={"course_section[name]": ""}, rows=rows),
        h("sections create long name", f"/courses/{c}/sections", "teacher", "POST", {"course_section[name]": "x" * 256}, rows=rows),
        Case("sections create api long name", f"/api/v1/courses/{c}/sections", "teacher", method="POST", write=True,
             form={"course_section[name]": "x" * 256}, rows=rows),
        Case("sections create api 255 name", f"/api/v1/courses/{c}/sections", "teacher", method="POST", write=True,
             form={"course_section[name]": "y" * 255}, rows=rows),
        Case("sections update api long name", f"/api/v1/sections/{sec}", "teacher", method="PUT", write=True,
             form={"course_section[name]": "x" * 256}, rows=rows),
        h("sections update long name", f"/courses/{c}/sections/{sec}", "teacher", "PUT", {"course_section[name]": "x" * 256}, rows=rows),
        h("sections destroy empty", f"/courses/{c}/sections/{s['section2']}", "teacher", "DELETE", {}, rows=rows),
        h("sections destroy with enrollments", f"/courses/{c}/sections/{sec}", "teacher", "DELETE", {}, rows=rows),
        h("sections destroy student", f"/courses/{c}/sections/{s['section2']}", "student", "DELETE", {}, rows=rows),
        h("sections destroy logged out", f"/courses/{c}/sections/{s['section2']}", None, "DELETE", {}, rows=rows),
        Case("sections destroy json empty", f"/courses/{c}/sections/{s['section2']}", "teacher", method="DELETE", write=True, form={}, rows=rows),
        Case("sections destroy json with enrollments", f"/courses/{c}/sections/{sec}", "teacher", method="DELETE", write=True, form={}, rows=rows),
        h("sections show teacher", f"/courses/{c}/sections/{sec}", "teacher"),
        h("sections show missing", f"/courses/{c}/sections/999999", "teacher"),
        h("sections show other course's section", f"/courses/{s['hidden']}/sections/{sec}", "teacher"),
        Case("user_count logged out", f"/courses/{c}/sections/user_count", None),
        Case("user_count teacher", f"/courses/{c}/sections/user_count", "teacher"),
        Case("crosslist_check logged out", f"/courses/{c}/sections/{sec}/crosslist/confirm/{s['hidden']}", None),
        Case("crosslist_check student", f"/courses/{c}/sections/{sec}/crosslist/confirm/{s['hidden']}", "student"),
    ]


def crosslist(s):
    c, s2, hc = s["course"], s["section2"], s["hidden"]
    rows = f"SELECT id, course_id, nonxlist_course_id, workflow_state FROM course_sections ORDER BY id"
    p = f"/courses/{c}/sections/{s2}/crosslist"
    return [
        h("crosslist teacher", p, "teacher", "POST", {"new_course_id": str(hc)}, rows=rows),
        h("crosslist same course", p, "teacher", "POST", {"new_course_id": str(c)}, rows=rows),
        h("crosslist missing new course", p, "teacher", "POST", {"new_course_id": "999999"}, rows=rows),
        h("crosslist missing section", f"/courses/{c}/sections/999999/crosslist", "teacher", "POST", {"new_course_id": str(hc)}, rows=rows),
        h("crosslist student", p, "student", "POST", {"new_course_id": str(hc)}, rows=rows),
        h("crosslist logged out", p, None, "POST", {"new_course_id": str(hc)}, rows=rows),
        h("crosslist stickiness", p, "teacher", "POST", {"new_course_id": str(hc), "override_sis_stickiness": "false"}, rows=rows),
        Case("crosslist json teacher", p, "teacher", method="POST", write=True, form={"new_course_id": str(hc)}, rows=rows),
        h("uncrosslist not crosslisted", p, "teacher", "DELETE", {}, rows=rows),
        h("uncrosslist student", p, "student", "DELETE", {}, rows=rows),
        Case("uncrosslist json not crosslisted", p, "teacher", method="DELETE", write=True, form={}, rows=rows),
    ]


def uncrosslist(s):
    c, s3, hc = s["course"], s["section3"], s["hidden"]
    rows = f"SELECT id, course_id, nonxlist_course_id, workflow_state FROM course_sections ORDER BY id"
    p = f"/courses/{hc}/sections/{s3}/crosslist"
    return [
        h("uncrosslist teacher", p, "teacher", "DELETE", {}, rows=rows),
        h("uncrosslist stickiness", p, "teacher", "DELETE", {"override_sis_stickiness": "false"}, rows=rows),
        h("uncrosslist student", p, "student", "DELETE", {}, rows=rows),
        h("uncrosslist logged out", p, None, "DELETE", {}, rows=rows),
        Case("uncrosslist json teacher", p, "teacher", method="DELETE", write=True, form={}, rows=rows),
    ]


def roster(s):
    hc = s["hidden"]
    return [
        h("roster hidden people student", f"/courses/{hc}/users", "student"),
        h("roster hidden people teacher", f"/courses/{hc}/users", "teacher"),
        h("roster hidden people outsider", f"/courses/{hc}/users", "outsider"),
        h("roster hidden people logged out", f"/courses/{hc}/users", None),
    ]


def show_format(s):
    c = s["course"]
    return [
        h("blah.png logged out", "/courses/blah.png", None, rows=ER),
        h("blah.png teacher", "/courses/blah.png", "teacher", rows=ER),
        h("999999.png teacher", "/courses/999999.png", "teacher", rows=ER),
        Case("blah.json teacher", "/courses/blah.json", "teacher", rows=ER),
        h(f"course.png teacher (still Rails)", f"/courses/{c}.png", "teacher", rows=ER),
    ]


ACCT = "SELECT id, name, parent_account_id, root_account_id, workflow_state FROM accounts ORDER BY id"
ROOT_SETTINGS = lambda s: f"SELECT settings FROM accounts WHERE id = {s['root']}"


def copy(s):
    c = s["course"]
    rows = lambda s: f"{ACCT}; {ROOT_SETTINGS(s)}; SELECT id, name, account_id FROM courses ORDER BY id"
    return [
        h("copy teacher", f"/courses/{c}/copy", "teacher", write=True, rows=rows),
        h("copy student", f"/courses/{c}/copy", "student", write=True, rows=rows),
        h("copy admin", f"/courses/{c}/copy", "admin", write=True, rows=rows),
        h("copy_course teacher", f"/courses/{c}/copy", "teacher", "POST", {"course[name]": "Copied"}, rows=rows),
        h("copy_course admin", f"/courses/{c}/copy", "admin", "POST", {"course[name]": "Copied"}, rows=rows),
    ]


def create(s):
    rows = lambda s: f"{ACCT}; {ROOT_SETTINGS(s)}; SELECT id, name, account_id, workflow_state FROM courses ORDER BY id"
    return [
        h("web create teacher (no mcc yet)", "/courses", "teacher", "POST", {"course[name]": "Mine"}, rows=rows),
        h("web create admin (no mcc yet)", "/courses", "admin", "POST", {"course[name]": "Mine"}, rows=rows),
        Case("web create json admin", "/courses", "admin", method="POST", write=True, form={"course[name]": "Mine"}, rows=rows),
        h("web create logged out", "/courses", None, "POST", {"course[name]": "Mine"}, rows=rows),
    ]


def misc(s):
    c = s["course"]
    return [
        h("self_enrollment missing course", "/courses/999999/self_enrollment/abc", "teacher"),
        h("self_enrollment teacher", f"/courses/{c}/self_enrollment/abc", "teacher"),
        h("offline_web_exports teacher", f"/courses/{c}/offline_web_exports", "teacher"),
        h("start_offline_web_export teacher", f"/courses/{c}/start_offline_web_export", "teacher"),
        Case("link_enrollment no params", f"/courses/{c}/link_enrollment", "admin", method="POST", form={}, write=True),
        Case("link_enrollment bad id", f"/courses/{c}/link_enrollment", "admin", method="POST", form={"enrollment_id": "abc"}, write=True),
        Case("move_enrollment bad id", f"/courses/{c}/move_enrollment/abc", "admin", method="POST", form={}, write=True),
        Case("move_enrollment no section", f"/courses/{c}/move_enrollment/{s['student_e']}", "admin", method="POST", form={}, write=True),
        h("move_enrollment no section html", f"/courses/{c}/move_enrollment/{s['student_e']}", "admin", "POST", {}),
    ]


def last_attended(s):
    c, st = s["course"], s["student"]
    rows = f"SELECT id, user_id, last_attended_at, updated_at FROM enrollments WHERE course_id = {c} ORDER BY id"
    p = f"/api/v1/courses/{c}/users/{st}/last_attended"
    return [
        Case("last_attended teacher", p, "teacher", method="PUT", form={"date": "2026-05-01T10:00:00Z"}, write=True, rows=rows),
        Case("last_attended teacher local", p, "teacher", method="PUT", form={"date": "2026-05-01 10:00"}, write=True, rows=rows),
        Case("last_attended teacher bad date", p, "teacher", method="PUT", form={"date": "nope"}, write=True, rows=rows),
        Case("last_attended teacher invalid date", p, "teacher", method="PUT", form={"date": "2026-13-45"}, write=True, rows=lambda s: rows + "; " + ER),
        Case("last_attended teacher no date", p, "teacher", method="PUT", form={}, write=True, rows=lambda s: rows + "; " + ER),
        Case("last_attended student", p, "student", method="PUT", form={"date": "2026-05-01"}, write=True, rows=rows),
        Case("last_attended logged out", p, None, method="PUT", form={"date": "2026-05-01"}, write=True, rows=rows),
        Case("last_attended missing course", f"/api/v1/courses/999999/users/{st}/last_attended", "teacher", method="PUT",
             form={"date": "2026-05-01"}, write=True, rows=rows),
        Case("last_attended other user", f"/api/v1/courses/{c}/users/{s['outsider']}/last_attended", "teacher", method="PUT",
             form={"date": "2026-05-01"}, write=True, rows=rows),
        Case("last_attended json suffix", p + ".json", "teacher", method="PUT", form={"date": "2026-05-02"}, write=True, rows=rows),
    ]


SETS = {
    "refuse": refuse,
    "sections": sections,
    "roster": roster,
    "crosslist": crosslist,
    "uncrosslist": uncrosslist,
    "show_format": show_format,
    "copy": copy,
    "last_attended": last_attended,
    "create": create,
    "misc": misc,
}
SETS["all"] = lambda s: [c for k, f in list(SETS.items()) if k != "all" for c in f(s)]
