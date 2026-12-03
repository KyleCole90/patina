"""Gate 1 case sets for fuc-tail3, on top of fuc-tail2's (and its
predecessors'). Every set has authorized, refused and logged-out requests."""
import importlib.util, os, sys
_DIR = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
_spec = importlib.util.spec_from_file_location("fuc_tail2_cases", os.path.join(_DIR, "fuc-tail2", "cases.py"))
_prev = importlib.util.module_from_spec(_spec)
_self = sys.modules.get(__name__)
_spec.loader.exec_module(_prev)
sys.modules["cases"] = _self
Case = _prev.Case
SETS = dict(_prev.SETS)

JSON_XHR = {"X-Requested-With": "XMLHttpRequest"}
ER_ROWS = lambda s: "SELECT category, message, user_id, request_method FROM error_reports ORDER BY id"
COURSE_ROWS = lambda s: (
    "SELECT id, name, course_code, account_id, workflow_state, updated_at FROM courses ORDER BY id; "
    "SELECT id, workflow_state, updated_at FROM enrollments ORDER BY id; "
    "SELECT course_id, event_type, event_source, user_id FROM auditor_course_records ORDER BY created_at, course_id"
)


def sis_publish(s):
    c = s["course"]
    out = []
    for who in ["teacher", "admin", "s1", "outsider", None]:
        w = who in ("teacher", "admin")
        out += [
            Case(f"publish_to_sis xhr {who}", f"/courses/{c}/details/sis_publish", who, "POST", headers=JSON_XHR, write=w, rows=ER_ROWS),
            Case(f"publish_to_sis html {who}", f"/courses/{c}/details/sis_publish", who, "POST", accept="text/html", write=w, rows=ER_ROWS),
            Case(f"publish_to_sis json {who}", f"/courses/{c}/details/sis_publish", who, "POST", write=w, rows=ER_ROWS),
        ]
    out.append(Case("publish_to_sis missing course", "/courses/999999/details/sis_publish", "teacher", "POST", headers=JSON_XHR))
    return out


def course_web(s):
    c2, c3 = s["course2"], s["course3"]
    out = []
    for who in ["admin", "teacher", "s1", None]:
        w = who in ("admin", "teacher")
        out += [
            Case(f"web delete json {who}", f"/courses/{c2}", who, "DELETE", form={"event": "delete"}, write=w, rows=COURSE_ROWS),
            Case(f"web delete html {who}", f"/courses/{c2}", who, "POST", accept="text/html",
                 form={"_method": "delete", "event": "delete"}, write=w, rows=COURSE_ROWS),
            Case(f"web conclude json {who}", f"/courses/{c2}", who, "DELETE", form={"event": "conclude"}, write=w, rows=COURSE_ROWS),
            Case(f"web conclude html created {who}", f"/courses/{c3}", who, "POST", accept="text/html",
                 form={"_method": "delete", "event": "conclude"}, write=w, rows=COURSE_ROWS),
            Case(f"web destroy no event {who}", f"/courses/{c3}", who, "DELETE", write=w, rows=COURSE_ROWS),
            Case(f"web create json {who}", "/courses", who, "POST",
                 form={"course[name]": "Web Made", "course[course_code]": "WM1"}, write=w, rows=COURSE_ROWS),
            Case(f"web create html {who}", "/courses", who, "POST", accept="text/html",
                 form={"course[name]": "Web Html", "enroll_me": "true"}, write=w, rows=COURSE_ROWS),
        ]
    out += [
        Case("web delete missing admin", "/courses/999999", "admin", "DELETE", form={"event": "delete"}),
        Case("web create blank name admin", "/courses", "admin", "POST", form={"course[name]": "x" * 300}, write=True, rows=COURSE_ROWS),
    ]
    return out


SETS.update({"sis_publish": sis_publish, "course_web": course_web})



def user_destroy(s):
    out = []
    for who in ["sa", "admin", "teacher", None]:
        w = who in ("sa", "admin")
        out += [
            Case(f"destroy s2 {who}", f"/api/v1/users/{s['s2_id']}", who, "DELETE", write=w),
            Case(f"destroy s1 {who}", f"/api/v1/users/{s['s1_id']}", who, "DELETE", write=w),
        ]
    out += [
        Case("destroy teacher sa", f"/api/v1/users/{s['teacher_id']}", "sa", "DELETE", write=True),
        Case("destroy outsider sa", f"/api/v1/users/{s['outsider_id']}", "sa", "DELETE", write=True),
    ]
    return out


SETS["user_destroy"] = user_destroy

PROFILE_ROWS = lambda s: (
    "SELECT id, short_name, pronouns, stuck_sis_fields, preferences, updated_at FROM users ORDER BY id; "
    "SELECT user_id, title, bio, pronunciation FROM user_profiles ORDER BY id"
)


def update_profile(s):
    out = []
    for who in ["s1", "teacher", "unreg", None]:
        w = who in ("s1", "teacher")
        out += [
            Case(f"update_profile json {who}", "/profile/update_profile", who, "PUT",
                 form={"user[short_name]": "Shorty", "user_profile[title]": "Dr", "user_profile[bio]": "Hello"}, write=w, rows=PROFILE_ROWS),
            Case(f"update_profile pronouns {who}", "/profile/update_profile", who, "PUT",
                 form={"pronouns": "", "user_profile[bio]": "x"}, write=w, rows=PROFILE_ROWS),
            Case(f"update_profile includes {who}", "/profile/update_profile", who, "PUT",
                 form={"user[short_name]": "S2", "includes[]": "links"}, write=w, rows=PROFILE_ROWS),
            Case(f"update_profile post method {who}", "/profile/update_profile", who, "POST",
                 form={"_method": "put", "user_profile[title]": "T"}, headers=JSON_XHR, write=w, rows=PROFILE_ROWS),
        ]
    out.append(Case("update_profile empty s1", "/profile/update_profile", "s1", "PUT", write=True, rows=PROFILE_ROWS))
    return out


SETS["update_profile"] = update_profile
