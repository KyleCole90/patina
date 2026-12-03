"""Gate 1 case sets for courses-a, on top of fuc-tail3's. Every set has
authorized, refused and logged-out requests."""
import importlib.util, os, sys
_DIR = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
_spec = importlib.util.spec_from_file_location("fuc_tail3_cases", os.path.join(_DIR, "fuc-tail3", "cases.py"))
_prev = importlib.util.module_from_spec(_spec)
_self = sys.modules.get(__name__)
_spec.loader.exec_module(_prev)
sys.modules["cases"] = _self
Case = _prev.Case
SETS = dict(_prev.SETS)
JSON_XHR = {"X-Requested-With": "XMLHttpRequest"}
ER_ROWS = lambda s: "SELECT category, message, user_id, request_method FROM error_reports ORDER BY id"


def probe(s):
    c = s["course"]
    out = []
    for path in ["/courses/abc/settings", f"/courses/{c}abc/settings", "/courses/999999/settings",
                 "/courses/10000000000001/settings", "/courses/abc/users", "/courses/abc", "/courses/999999"]:
        for who in ["teacher", None]:
            out.append(Case(f"probe {path} {who}", path, who, accept="text/html", rows=ER_ROWS))
    out.append(Case("probe xhr", "/courses/999999/settings", "teacher", headers=JSON_XHR, rows=ER_ROWS))
    return out


SETS["probe"] = probe


COURSE_ROW = lambda s: (
    f"SELECT name, course_code, license, storage_quota, home_page_announcement_limit, settings, updated_at "
    f"FROM courses WHERE id = {s['course']}"
)


def update_validations(s):
    c = s["course"]
    long = "x" * 300
    forms = {
        "long name": {"course[name]": long},
        "long code": {"course[course_code]": long},
        "bad license": {"course[license]": "nope"},
        "good license": {"course[license]": "cc_by"},
        "bad format": {"course[course_format]": "space"},
        "good format": {"course[course_format]": "online"},
        "same quota": {"course[storage_quota_mb]": "500"},
        "limit 0": {"course[home_page_announcement_limit]": "0"},
        "limit 40": {"course[home_page_announcement_limit]": "40"},
        "limit abc": {"course[home_page_announcement_limit]": "abc"},
        "limit 7x": {"course[home_page_announcement_limit]": "7x"},
        "quota_mb abc": {"course[storage_quota_mb]": "abc"},
        "quota_mb -5": {"course[storage_quota_mb]": "-5"},
        "quota_mb 3.7": {"course[storage_quota_mb]": "3.7"},
        "quota_mb 20": {"course[storage_quota_mb]": "20"},
        "quota abc": {"course[storage_quota]": "abc"},
        "quota 1e6": {"course[storage_quota]": "1e6"},
        "quota 2500000": {"course[storage_quota]": "2500000"},
        "quota -1": {"course[storage_quota]": "-1"},
    }
    out = []
    for name, form in forms.items():
        out.append(Case(f"update {name} admin", f"/api/v1/courses/{c}", "admin", "PUT", form=form, write=True, rows=COURSE_ROW))
    out.append(Case("update long name teacher", f"/api/v1/courses/{c}", "teacher", "PUT", form=forms["long name"], write=True, rows=COURSE_ROW))
    out.append(Case("update limit 40 s1", f"/api/v1/courses/{c}", "s1", "PUT", form=forms["limit 40"], write=True, rows=COURSE_ROW))
    out.append(Case("update limit 40 logged out", f"/api/v1/courses/{c}", None, "PUT", form=forms["limit 40"], write=True, rows=COURSE_ROW))
    return out


SETS["update_validations"] = update_validations


def pages(s):
    c = s["course"]
    out = []
    for path in [f"/api/v1/courses/{c}/recent_students", f"/api/v1/courses/{c}/content_share_users?search_term=te",
                 f"/api/v1/courses/{c}/bulk_user_progress", "/api/v1/courses"]:
        sep = "&" if "?" in path else "?"
        for pg in ["0", "-1", "abc", "2", "99999999999999999999", "9223372036854775807", "1x"]:
            out.append(Case(f"page {pg} {path}", f"{path}{sep}page={pg}&per_page=1", "teacher", rows=ER_ROWS))
    out.append(Case("page logged out", f"/api/v1/courses/{c}/recent_students?page=0", None, rows=ER_ROWS))
    out.append(Case("page student", f"/api/v1/courses/{c}/recent_students?page=0", "s1", rows=ER_ROWS))
    return out


SETS["pages"] = pages


def notfound(s):
    c, g = s["course"], s["group"]
    out = []
    paths = []
    for bad in ["abc", "999999", f"{c}x", "sis_course_id:nope"]:
        paths += [f"/courses/{bad}", f"/courses/{bad}/settings", f"/courses/{bad}/users", f"/courses/{bad}/link_validator",
                  f"/courses/{bad}/confirm_action", f"/courses/{bad}/users/prior", f"/courses/{bad}/user_services",
                  f"/courses/{bad}/statistics", f"/courses/{bad}/copy"]
    paths += [f"/courses/{c}", f"/courses/{c}/settings", f"/courses/{c}/statistics", f"/courses/{c}/copy",
              "/groups/abc/user_services", "/groups/999999/user_services", f"/groups/{g}/user_services"]
    for p in paths:
        for who in ["teacher", "s1"]:
            out.append(Case(f"nf {p} {who}", p, who, accept="text/html", rows=ER_ROWS))
    out.append(Case("nf xhr", "/courses/abc/settings", "teacher", headers=JSON_XHR, rows=ER_ROWS))
    for p in ["/api/v1/users/abc/tabs", "/api/v1/accounts/abc/tabs", "/api/v1/groups/abc/tabs", "/api/v1/users/abc/courses",
              "/api/v1/accounts/abc/courses", f"/api/v1/courses/{c}/users/abc", f"/api/v1/courses/{c}/users/abc/progress",
              "/api/v1/users/self/courses?account_id=abc"]:
        for who in ["admin", "teacher", None]:
            out.append(Case(f"nf {p} {who}", p, who, rows=ER_ROWS))
    for who in ["admin", "teacher"]:
        out.append(Case(f"nf create acct abc {who}", "/api/v1/accounts/abc/courses", who, "POST", form={"course[name]": "x"}, rows=ER_ROWS))
        out.append(Case(f"nf batch acct abc {who}", "/api/v1/accounts/abc/courses", who, "PUT", form={"event": "offer", "course_ids[]": str(c)}, rows=ER_ROWS))
    return out


SETS["notfound"] = notfound
