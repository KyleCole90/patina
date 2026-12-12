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
SETS["all"] = lambda s: [c for f in (xroot, w22a, w22b, w22c) for c in f(s)]


def course_home(s):
    out = []
    for key, who in [("pub", None), ("pub", "outsider"), ("course", None), ("course", "outsider"),
                     ("course", "teacher"), ("course", "student"), ("c_deleted", None)]:
        out.append(h(f"{key} home {who}", f"/courses/{s[key]}", who, write=True))
    for q in ["?view=feed", "?view=unknown", "?for_reload=1", "?verification=bad", "?view=notifications"]:
        out.append(h(f"public home {q}", f"/courses/{s['pub']}{q}", None, write=True))
    for who in ["student", "outsider", None]:
        for ext in [".mp4", ""]:
            out.append(h(f"media{ext} {who}", f"/courses/{s['course']}/media_download{ext}?entryId=someMediaId", who, write=True))
    out.append(Case("media mp4 rack", f"/courses/{s['xcourse']}/media_download.mp4?entryId=someMediaId",
                    "xstudent", accept="*/*", write=True))
    out.append(Case("media mp4 accept", f"/courses/{s['course']}/media_download.mp4?entryId=someMediaId",
                    "student", accept="video/mp4", write=True))
    return out


SETS["course_home"] = course_home


def course_flags(s):
    out = []
    for key in ["flagged", "tools", "legacy", "french", "progress", "syllabus", "wiki", "assignments"]:
        for who in (["teacher", "student", "outsider", None] if key in ("flagged", "tools") else [None, "teacher"]):
            out.append(h(f"{key} home {who}", f"/courses/{s[key]}", who, write=True))
            if key in ("flagged", "tools"):
                out.append(h(f"{key} settings {who}", f"/courses/{s[key]}/settings", who, write=True))
    for who in ["teacher", "student", None]:
        out.append(h(f"notifications {who}", f"/courses/{s['flagged']}?view=notifications", who, write=True))
    for who in ["teacher", "student", None]:
        out.append(h(f"syllabus standalone {who}", f"/courses/{s['syllabus']}/assignments/syllabus", who, write=True))
        out.append(h(f"profile communication {who}", "/profile/communication", who, write=True))
    for key in ["first", "second", "join"]:
        for who in ["teacher", "student", None]:
            out.append(h(f"{key} home {who}", f"/courses/{s[key]}", who, write=True))
        out.append(h(f"{key} settings", f"/courses/{s[key]}/settings", "teacher", write=True))
    for who in ["outsider", "student", None, "admin"]:
        out.append(h(f"course index {who}", "/courses", who, write=True))
    for who in ["teacher", "student", "outsider", None]:
        out.append(j(f"section identifiers {who}", f"/api/v1/sections/{s['section']}/users?include[]=lti_id&include[]=uuid&include[]=enrollments&include[]=email", who, write=True))
    out.append(h("course index accessibility", "/courses?cc_sort=accessibility&cc_order=desc", "outsider", write=True))
    c = s["join"]
    out.append(j("reset code admin", f"/api/v1/courses/{c}/reset_content", "admin", method="POST", form={}))
    for who in ["teacher", "student", None]:
        out.append(j(f"update code {who}", f"/courses/{c}", who, method="PUT", form={"course[name]": "Edited"}))
        out.append(j(f"reset code {who}", f"/api/v1/courses/{c}/reset_content", who, method="POST", form={}))
    out.append(j("reset defaults admin", f"/api/v1/courses/{s['reset_defaults']}/reset_content", "admin", method="POST", form={}))
    for who in ["admin", "teacher", "student", None]:
        out.append(h(f"roster policy {who}", f"/courses/{c}/users/{s['student']}", who, write=True))
    for who in ["student", "outsider", None]:
        out.append(h(f"self enroll previous term {who}", "/enroll/ABCDEF?authentication_provider=canvas", who, write=True))
        out.append(h(f"self enroll open {who}", "/enroll/JKLMNP", who, write=True))
    for key in ["missing", "deleted"]:
        out.append(h(f"wiki {key} front page", f"/courses/{s[key]}", None, write=True))
    out.append(h("admin subaccount lookup", f"/courses/{s['first']}/settings", "admin", write=True))
    for page in [1, 2, 9999]:
        out.append(Case(f"numeric enrollments {page}", f"/api/v1/users/self/enrollments?page={page}&per_page=2", token="student", write=True))
    import base64
    key = b'["TeacherEnrollment","2026-01-01T00:00:00.000000Z","2027-01-01T00:00:00.000000Z",0]'
    anchor = base64.urlsafe_b64encode(key).decode().rstrip("=")
    for who in ["admin", "student", None]:
        out.append(j(f"temporary missing anchor {who}", f"/api/v1/users/{s['provider']}/enrollments?temporary_enrollment_recipients_for_provider=true&page=bookmark:{anchor}", who, write=True))
    return out


SETS["course_flags"] = course_flags


def course_writes(s):
    path = f"/api/v1/accounts/{s['root']}/courses"
    cases = []
    for name, values in [
        ("locale", {"locale": "fr"}),
        ("bad locale", {"locale": "no_such_locale"}),
        ("blank locale", {"locale": ""}),
        ("zone", {"time_zone": "Mountain Time (US & Canada)"}),
        ("bad zone", {"time_zone": "Nowhere"}),
        ("blank sis", {"sis_course_id": ""}),
        ("child", {"account_id": str(s["child"])}),
        ("missing child", {"account_id": "89898989"}),
        ("invalid child", {"account_id": "not-a-number"}),
        ("unpermitted image", {"image_url": "https://example.org/image.jpg"}),
    ]:
        form = {f"course[{key}]": value for key, value in values.items()}
        cases.append(j("create " + name, path, "admin", "POST", form))
    for who in ["student", None]:
        cases.append(j(f"create {who}", path, who, "POST", {"course[locale]": "fr"}))
    for who in ["admin", "student", None]:
        ids = [s["wiki"], "sis_course_id:batch-id", "sis_integration_id:batch-integration",
               "hex:sis_course_id:62617463682d6964", "uuid:" + s["batch_uuid"], "bad:id",
               "lti_context_id:" + s["batch_lti"], s["wiki"]]
        cases.append(j(f"batch mixed {who}", path, who, "PUT", {"course_ids[]": ids, "event": "offer"}))
    cases.append(j("batch overflow", path, "admin", "PUT", {"course_ids[]": ["9999999999999999999"], "event": "conclude"}))
    cases.append(j("batch deduplicate", path, "admin", "PUT", {"course_ids[]": [s["wiki"]] * 501, "event": "offer"}))
    enroll = f"/courses/{s['wiki']}/enroll_users"
    for label, params in [
        ("bad role", {"enrollment_type": "nonexistent"}),
        ("inactive", {"role_id": s["inactive_role"]}),
        ("inactive name", {"enrollment_type": "Retired student"}),
        ("custom", {"enrollment_type": "Visiting student", "user_tokens[]": [s["enroll_token"]]}),
        ("bad id", {"role_id": "bogus", "user_tokens[]": ["invalid"]}),
        ("duplicate", {"user_tokens[]": [s["enroll_token"], s["enroll_token"].split("_")[0] + "_bad"]}),
        ("global", {"user_tokens[]": ["20000000000001_bad"]}),
        ("empty", {}),
    ]:
        cases.append(j("enroll " + label, enroll, "admin", "POST", params))
    for who in ["student", None]:
        cases.append(j(f"enroll {who}", enroll, who, "POST", {"enrollment_type": "Visiting student"}))
    cases.append(j("enroll concluded", f"/courses/{s['finished']}/enroll_users", "admin", "POST", {}))
    return cases


SETS["course_writes"] = course_writes
