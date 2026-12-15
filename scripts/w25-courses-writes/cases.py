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
    view: str = None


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


def sections(s):
    sec = f"/api/v1/sections/{s['sec']}"
    term = f"/accounts/{s['root']}/terms/{s['term']}"
    return [
        j("destroy section", sec, "teacher", "DELETE"),
        j("destroy refused", sec, "student", "DELETE"),
        j("destroy logged out", sec, None, "DELETE"),
        j("section suffix", sec + ".xml", "teacher", write=True),
        j("term suffix", term + ".html", "admin", "PUT", {"enrollment_term[name]": "Updated"}),
        j("term xml", term + ".xml", "admin", "DELETE"),
        j("fr short", f"/api/v1/sections/{s['fr']}", "teacher", "PUT", {"course_section[name]": ""}),
        j("fr denied", f"/api/v1/sections/{s['fr']}", "student", "PUT", {"course_section[name]": "Denied"}),
        j("self visitor", f"/api/v1/courses/{s['sy']}/enrollments", "visitor", "POST",
          {"enrollment[user_id]": "self", "enrollment[self_enrollment_code]": "ABCDEF"}),
    ]


def updates(s):
    return [j(name, f"/api/v1/courses/{s['sy']}", who, "PUT",
              {f"course[{k}]": v for k, v in fields.items()}) for name, who, fields in [
        ("move", "admin", {"account_id": s["sub"]}),
        ("move root", "site", {"root_account_id": s["foreign"]}),
        ("mixed", "admin", {"event": "conclude", "name": "Done"}),
        ("syllabus mixed", "teacher", {"name": "Fresh", "syllabus_body": "Hello"}),
    ]] + [h("copy invalid", f"/courses/{s['sy']}/copy", "admin", "POST",
           {"course[name]": "Copy", "date_shift_options[shift_dates]": "1", "date_shift_options[remove_dates]": "1"})]


SETS.update(sections=sections, updates=updates, wave26=lambda s: sections(s) + updates(s))


def more(s):
    return [
        j("mixed delete", f"/api/v1/courses/{s['sy']}", "admin", "PUT", {"course[event]": "delete", "course[name]": "Gone"}),
        j("csp invalid", f"/api/v1/courses/{s['sy']}", "admin", "PUT", {"course[disable_csp]": "true", "course[locale]": "bad-locale"}),
        j("future offer", f"/api/v1/courses/{s['future']}", "admin", "PUT", {"course[event]": "offer"}),
        j("dated syllabus", f"/api/v1/courses/{s['dated']}", "teacher", "PUT", {"course[syllabus_body]": "Dates"}),
        j("syllabus claimed", f"/api/v1/courses/{s['future']}", "teacher", "PUT", {"course[syllabus_body]": "Dates"}),
        j("mastery", f"/api/v1/courses/{s['cr_on']}", "teacher", "PUT", {"course[conditional_release]": "false"}),
        j("homeroom", f"/api/v1/courses/{s['subject']}", "admin", "PUT",
          {"course[homeroom_course_id]": s["home"], "course[sync_enrollments_from_homeroom]": "true"}),
        j("wiki roles", f"/api/v1/courses/{s['sy']}", "teacher", "PUT",
          {"course[default_wiki_editing_roles]": "teachers,students", "update_default_pages": "1"}),
        h("sv reuse", f"/courses/{s['react']}/student_view", "teacher", "POST"),
        h("sv create", f"/courses/{s['sy']}/student_view", "teacher", "POST"),
        j("destroy filter", f"/api/v1/sections/{s['sec']}", "teacher", "DELETE"),
    ]


SETS.update(more=more)


def extra(s):
    resets = []
    for key in ["sv", "sy"]:
        c = h("reset " + key, f"/courses/{s[key]}/test_student", "teacher", "DELETE")
        c.view = "sv"
        resets.append(c)
    return resets + [
        h("group services", f"/groups/{s['group']}/user_services", "teacher", write=True),
        h("group denied", f"/groups/{s['group']}/user_services", "outsider", write=True),
        h("group anonymous", f"/groups/{s['group']}/user_services", None, write=True),
        h("group restricted member", f"/groups/{s['group']}/user_services", "student", write=True),
        h("course services", f"/courses/{s['sy']}/user_services", "teacher", write=True),
        h("course services denied", f"/courses/{s['sy']}/user_services", "outsider", write=True),
        h("course services anonymous", f"/courses/{s['sy']}/user_services", None, write=True),
        j("restricted offer", f"/api/v1/courses/{s['future']}", "admin", "PUT", {"course[event]": "offer"}),
    ]


SETS.update(extra=extra)


def supplement(s):
    path = f"/api/v1/sections/{s['fr_root']}"
    root = {"X-Canvas-Test-Domain-Root-Account": str(s["foreign"])}
    return [
        j("fr root short", path, "visitor", "PUT", {"course_section[name]": ""}, headers=root),
        j("fr root dates", path, "visitor", "PUT",
          {"course_section[start_at]": "2027-01-01", "course_section[end_at]": "2026-01-01"}, headers=root),
        j("fr root success", path, "visitor", "PUT", {"course_section[name]": "Nom"}, headers=root),
        j("unconclude", f"/api/v1/courses/{s['closed']}", "admin", "PUT", {"course[event]": "unconclude", "course[name]": "Open"}),
        j("closed syllabus", f"/api/v1/courses/{s['closed']}", "admin", "PUT", {"course[syllabus_body]": "Body"}),
        j("created syllabus", f"/api/v1/courses/{s['created']}", "admin", "PUT", {"course[syllabus_body]": "Body"}),
        j("syllabus code", f"/api/v1/courses/{s['sy']}", "admin", "PUT", {"course[syllabus_body]": "Body", "course[course_code]": "Code"}),
        j("invite new", f"/courses/{s['notified']}/enroll_users", "teacher", "POST", {"user_list": "fresh@example.com"}),
        h("selective invalid", f"/courses/{s['sy']}/copy", "admin", "POST",
          {"course[name]": "Copy", "selective_import": 1, "date_shift_options[shift_dates]": "1", "date_shift_options[remove_dates]": "1"}),
    ]


SETS.update(supplement=supplement)


def missing_role(s):
    return [h("sv missing role", f"/courses/{s['sy']}/student_view", "teacher", "POST")]


SETS.update(missing_role=missing_role)
