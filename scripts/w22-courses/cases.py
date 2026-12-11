"""Gate 1 cases for w22-courses."""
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
ER = "SELECT category, message, user_id, request_method FROM error_reports ORDER BY id"


def h(name, path, who, method="GET", form=None, write=None, rows=None):
    return Case(name, path, who, method=method, accept=HTML, form=form,
                write=(method != "GET") if write is None else write, rows=rows)


def j(name, path, who, method="GET", form=None, write=None, rows=None):
    return Case(name, path, who, method=method, accept=JSON, form=form,
                write=(method != "GET") if write is None else write, rows=rows)


def xroot(s):
    c = s["xcourse"]
    out = []
    for who in ["rr_user", "xteacher", "xstudent", "admin", "site_adm", "outsider", None]:
        out.append(h(f"x roster_user {who} -> xstudent", f"/courses/{c}/users/{s['xstudent']}", who, write=True))
    out.append(h("x roster_user rr_user -> xteacher", f"/courses/{c}/users/{s['xteacher']}", "rr_user", write=True))
    out.append(h("x roster_user xteacher -> missing", f"/courses/{c}/users/999999", "xteacher", write=True))
    return out


def w22a(s):
    c, sec, root = s["course"], s["section"], s["root"]
    out = [
        h("notebook.json html", f"/courses/{c}/notebook.json", "teacher"),
        Case("notebook.json json", f"/courses/{c}/notebook.json", "teacher", accept=JSON),
        h("notebook.xml", f"/courses/{c}/notebook.xml", "teacher"),
        h("notebook", f"/courses/{c}/notebook", "teacher"),
        h("roster_user past i64", f"/courses/{c}/users/9999999999999999999", "teacher", write=True),
        h("roster_user 20 digits", f"/courses/{c}/users/99999999999999999999", "teacher"),
        h("roster_user other shard", f"/courses/{c}/users/10000000000004", "teacher", write=True),
        j("courses#user sis", f"/api/v1/courses/{c}/users/sis_user_id:sis_student", "teacher"),
        j("courses#user sis missing", f"/api/v1/courses/{c}/users/sis_user_id:nope", "teacher"),
        j("term 12abc", f"/api/v1/accounts/{root}/terms/12abc", "admin"),
        j("term space id", f"/api/v1/accounts/{root}/terms/%201", "admin"),
        j("section 12abc", f"/api/v1/sections/12abc", "teacher"),
        j("course sections 12abc", f"/api/v1/courses/12abc/sections", "teacher"),
        j("account abc terms", f"/api/v1/accounts/abc/terms", "admin"),
        j("course users huge page", f"/api/v1/courses/{c}/users?page=99999999999999999999", "teacher"),
        j("course users i64 page", f"/api/v1/courses/{c}/users?page=9223372036854775807&per_page=10", "teacher"),
        j("section users huge page", f"/api/v1/sections/{sec}/users?page=99999999999999999999", "teacher"),
        j("section users search none", f"/api/v1/sections/{sec}/users?search_term=zzzz", "teacher"),
        j("section users search none p3", f"/api/v1/sections/{sec}/users?search_term=zzzz&page=3", "teacher"),
    ]
    for p in range(1, 5):
        out.append(j(f"section users per_page=1 page={p}", f"/api/v1/sections/{sec}/users?page={p}&per_page=1", "teacher"))
    for q in ["", "?page=2", "?page=3", "?page=abc", "?page=0", "?term_name=Term&page=2", "?page=2&foo=bar%20baz", "?term_name=Term%201"]:
        out.append(h(f"terms html {q}", f"/accounts/{root}/terms{q}", "admin", write=True))
    p = s["prior"]
    for q in ["", "?page=2", "?page=3", "?page=0", "?page=2&x=a%20b"]:
        out.append(h(f"prior_users {q}", f"/courses/{p}/users/prior{q}", "teacher"))
    out += [
        h("courses index extra param", "/courses?foo=1&cc_sort=course", "teacher"),
        h("courses index spaced sort", "/courses?cc_sort=a%20b&pc_order=desc", "teacher"),
        h("confirm_action bogus teacher", f"/courses/{c}/confirm_action?event=bogus", "teacher"),
        h("confirm_action bogus admin", f"/courses/{c}/confirm_action?event=bogus", "admin"),
        h("user_services outsider", f"/courses/{c}/user_services", "outsider"),
        h("user_services student", f"/courses/{c}/user_services", "student"),
    ]
    for m in ["put", "patch", "options", "get", "head", "foo", "delete", "post"]:
        out.append(h(f"student_view _method={m}", f"/courses/{c}/student_view", "teacher", method="POST", form={"_method": m}))
    out.append(h("student_view/1 _method=delete", f"/courses/{c}/student_view/1", "teacher", method="POST", form={"_method": "delete"}))
    out.append(h("student_view GET _method=put", f"/courses/{c}/student_view?_method=put", "teacher", write=True))
    out.append(h("reset_test_student teacher", f"/courses/{c}/test_student", "teacher", method="DELETE"))
    out.append(h("reset_test_student _method", f"/courses/{c}/test_student", "teacher", method="POST", form={"_method": "delete"}))
    out.append(j("reset_test_student student json", f"/courses/{c}/test_student", "student", method="DELETE"))
    for p in ["1.xml", "1.json", "1.json.json", "999.xml"]:
        out.append(j(f"api term show {p}", f"/api/v1/accounts/{s['root']}/terms/{p}", "admin"))
        out.append(j(f"api term update {p}", f"/api/v1/accounts/{s['root']}/terms/{p}", "admin", method="PUT", form={"enrollment_term[name]": "T1"}))
    out.append(j("api term destroy 999.xml", f"/api/v1/accounts/{s['root']}/terms/999.xml", "admin", method="DELETE"))
    for p in ["1", "01", "%201", "+1"]:
        out.append(h(f"section show id {p}", f"/courses/{c}/sections/{p}", "teacher"))
        out.append(h(f"section show course {p}", f"/courses/{p}/sections/{s['section']}", "teacher"))
    return out


def w22b(s):
    ic = s["inv_course"]
    out = []
    for name, ref in [("cross-host", "http://evil.example/x?y=1"), ("empty", ""), ("relative", "/foo/bar"), ("same host", "http://www.example.com/courses")]:
        out.append(Case(f"enrollment_invitation accept referer {name}", f"/courses/{ic}/enrollment_invitation", "student",
                        method="POST", accept=HTML, form={"accept": "1"}, headers={"Referer": ref}, write=True))
    fc = s["fr_course"]
    out += [
        j("fr course users", f"/api/v1/courses/{fc}/users", "teacher"),
        j("fr course users include", f"/api/v1/courses/{fc}/users?include[]=enrollments&include[]=email", "teacher"),
        j("fr course search_users", f"/api/v1/courses/{fc}/search_users", "teacher"),
    ]
    return out


def w22c(s):
    out = []
    for name, cid in [("plain", s["course"]), ("export", s["exp_course"])]:
        out.append(h(f"web reset {name}", f"/courses/{cid}/reset", "admin", method="POST", form={}))
        out.append(j(f"api reset_content {name}", f"/api/v1/courses/{cid}/reset_content", "admin", method="POST", form={}))
    out.append(j("api reset_content self enrollment", f"/api/v1/courses/{s['se_course']}/reset_content", "admin", method="POST", form={}))
    out.append(j("api section destroy (gradebook filter)", f"/api/v1/sections/{s['empty_sec']}", "teacher", method="DELETE"))
    out.append(h("web section destroy (gradebook filter)", f"/courses/{s['course']}/sections/{s['empty_sec2']}", "teacher", method="POST", form={"_method": "delete"}))
    out.append(j("api reset_content stuck", f"/api/v1/courses/{s['stuck_course']}/reset_content", "admin", method="POST", form={}))
    return out


SETS = {
    "w22c": w22c,
    "w22b": w22b,
    "xroot": xroot,
    "w22a": w22a,
}
SETS["all"] = lambda s: [c for k, f in list(SETS.items()) if k != "all" for c in f(s)]
