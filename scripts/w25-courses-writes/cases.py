"""Gate 1 cases for w25-courses-writes."""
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


def h(name, path, who, method="GET", form=None, write=None, headers=None):
    return Case(name, path, who, method=method, accept=HTML, form=form, headers=headers or {},
                write=(method != "GET") if write is None else write)


def j(name, path, who, method="GET", form=None, write=None, headers=None):
    return Case(name, path, who, method=method, accept=JSON, form=form, headers=headers or {},
                write=(method != "GET") if write is None else write)


def callbacks(s):
    a = s["a"]
    return [
        j("delete student adhoc", f"/api/v1/courses/{a}/enrollments/{s['se']}?task=delete", "teacher", "DELETE"),
        j("delete student2 shared", f"/api/v1/courses/{a}/enrollments/{s['s2e']}?task=delete", "teacher", "DELETE"),
        j("delete final grader", f"/api/v1/courses/{a}/enrollments/{s['t2e']}?task=delete", "teacher", "DELETE"),
        j("conclude final grader", f"/api/v1/courses/{a}/enrollments/{s['t2e']}?task=conclude", "teacher", "DELETE"),
        j("delete student refused", f"/api/v1/courses/{a}/enrollments/{s['se']}?task=delete", "student2", "DELETE"),
        j("delete unenroll web", f"/courses/{a}/unenroll/{s['se']}", "teacher", "DELETE"),
    ]


def course(s):
    out = [
        j("paces off", f"/api/v1/courses/{s['pc']}", "teacher", "PUT", {"course[enable_course_paces]": "false"}),
        j("paces off student", f"/api/v1/courses/{s['pc']}", "student", "PUT", {"course[enable_course_paces]": "false"}),
        j("delete course", f"/api/v1/courses/{s['d']}?event=delete", "admin", "DELETE"),
        j("conclude course", f"/api/v1/courses/{s['c']}?event=conclude", "admin", "DELETE"),
        j("conclude via update", f"/api/v1/courses/{s['c']}", "teacher", "PUT", {"course[event]": "conclude"}),
        j("temp dates", f"/api/v1/courses/{s['tc']}", "teacher", "PUT",
          {"course[start_at]": "2026-02-01T00:00:00Z", "course[restrict_enrollments_to_course_dates]": "true"}),
        j("term dates", f"/api/v1/accounts/{s['root']}/terms/{s['term']}", "admin", "PUT",
          {"enrollment_term[end_at]": "2026-12-31T00:00:00Z"}),
        j("cr on", f"/api/v1/courses/{s['sy']}", "teacher", "PUT", {"course[conditional_release]": "true"}),
        j("cr off", f"/api/v1/courses/{s['cr_on']}", "teacher", "PUT", {"course[conditional_release]": "false"}),
        j("cr false over nil", f"/api/v1/courses/{s['sy']}", "teacher", "PUT", {"course[conditional_release]": "false"}),
        j("account_id ignored", f"/api/v1/courses/{s['sy']}", "teacher", "PUT", {"course[account_id]": str(s["sub"])}),
        j("account_id same", f"/api/v1/courses/{s['sy']}", "admin", "PUT", {"course[account_id]": str(s["root"])}),
        j("account_id missing", f"/api/v1/courses/{s['sy']}", "admin", "PUT", {"course[account_id]": "999999"}),
        j("root_account_id ignored", f"/api/v1/courses/{s['sy']}", "admin", "PUT", {"course[root_account_id]": "999999"}),
        j("cr same", f"/api/v1/courses/{s['cr_on']}", "teacher", "PUT", {"course[conditional_release]": "true"}),
    ]
    for name, body in [
        ("iframe", '<p><iframe src="http://www.example.com/media_attachments_iframe/1?type=video&amp;embedded=true"></iframe></p>'),
        ("nul", "<p>a\x00b</p>"),
        ("nul text", "a\x00b"),
    ]:
        out.append(j("syllabus " + name, f"/api/v1/courses/{s['sy']}", "teacher", "PUT", {"course[syllabus_body]": body}))
        out.append(j("create syllabus " + name, f"/api/v1/accounts/{s['root']}/courses", "admin", "POST",
                     {"course[name]": "New", "course[syllabus_body]": body}))
    return out


def enroll(s):
    e = s["e"]
    p = f"/courses/{e}/enroll_users"
    out = []
    for name, form in [
        ("existing+new email", {"user_list": "student.one@example.com, \"Brand New\" <brand.new@example.com>"}),
        ("new teacher", {"user_list": "fresh@example.com", "enrollment_type": "TeacherEnrollment"}),
        ("sis + login", {"user_list": "out.sider@example.com\nnobody-here"}),
        ("fake token", {"user_tokens[]": s["tok_fake"]}),
        ("reactivate deleted", {"user_tokens[]": s["tok_student2"]}),
        ("observer link", {"user_tokens[]": s["tok_newbie"]}),
        ("xlisted", {"user_tokens[]": s["tok_student"], "course_section_id": str(s["xl_sec"])}),
        ("observer type", {"user_tokens[]": s["tok_outsider"], "enrollment_type": "ObserverEnrollment"}),
        ("limit priv", {"user_tokens[]": s["tok_outsider"], "limit_privileges_to_course_section": "1"}),
    ]:
        out.append(j("enroll " + name, p, "teacher", "POST", form))
    out.append(j("enroll refused", p, "student", "POST", {"user_list": "x@example.com"}))
    out.append(j("enroll no default", f"/courses/{s['nodef']}/enroll_users", "teacher", "POST", {"user_tokens[]": s["tok_outsider"]}))
    out.append(j("enroll no default refused", f"/courses/{s['nodef']}/enroll_users", "student", "POST", {"user_tokens[]": s["tok_outsider"]}))
    out.append(h("student view sync", f"/courses/{s['sv']}/student_view", "teacher", "POST"))
    out.append(j("restore completed", f"/api/v1/courses/{s['rs']}/enrollments", "admin", "POST",
                 {"enrollment[user_id]": str(s["outsider"]), "enrollment[type]": "StudentEnrollment",
                  "enrollment[enrollment_state]": "completed"}))
    out.append(h("invitation none", f"/courses/{s['a']}/enrollment_invitation", "outsider", "POST", {"accept": "1"}))
    return out


SETS = {
    "cb": callbacks,
    "course": course,
    "enroll": enroll,
    "all": lambda s: callbacks(s) + course(s) + enroll(s),
}
