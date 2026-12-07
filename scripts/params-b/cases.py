"""Gate 1 cases for params-b. Each request runs on both servers; write
cases get a full DB diff before/after each side."""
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
    write: bool = False
    rows: object = None
    follow: bool = False


HTML = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"


def pages(name, path, who, per_page, tokens=("first", None, "2", "x", "bookmark:WzFd", "bookmark:!!")):
    sep = "&" if "?" in path else "?"
    out = [Case(f"{name} per_page={per_page}", f"{path}{sep}per_page={per_page}", who, follow=True)]
    for t in tokens:
        if t is None:
            continue
        out.append(Case(f"{name} page={t}", f"{path}{sep}per_page={per_page}&page={t}", who))
    return out


def bookmarks(s):
    u = s["s1"]
    c = []
    for pp in (5, 100):
        c += pages("tokens", f"/api/v1/users/{u}/user_generated_tokens", "s1", pp)
        c += pages("logins", f"/api/v1/users/{u}/logins", "s1", pp)
        c += pages("graded", f"/api/v1/users/{u}/graded_submissions", "s1", pp)
    c += [Case("tokens refused", f"/api/v1/users/{u}/user_generated_tokens", "s2"),
          Case("logins refused", f"/api/v1/users/{u}/logins", "s2"),
          Case("graded refused", f"/api/v1/users/{u}/graded_submissions", "s2"),
          Case("tokens logged out", f"/api/v1/users/{u}/user_generated_tokens")]
    return c


XHR = {"X-Requested-With": "XMLHttpRequest"}
BROWSERISH = "application/json, text/javascript, */*; q=0.01"


def errors(s):
    """ParameterMissing pages and NoMethodError 500s for missing params."""
    crs, root, cm = s["course"], s["root"], s["comment"]
    c = []
    for label, h, acc in (("xhr", XHR, BROWSERISH), ("html", {}, HTML), ("json", {}, "application/json")):
        c += [Case(f"assignments#create no param {label}", f"/courses/{crs}/assignments", "teacher", "POST", acc, h, form={"x": "1"}, write=True),
              Case(f"assignments#create empty hash {label}", f"/courses/{crs}/assignments", "teacher", "POST", acc, h, json_body={"assignment": {}}, write=True),
              Case(f"submission_comments#update no param {label}", f"/submission_comments/{cm}", "teacher", "PUT", acc, h, form={"x": "1"}, write=True),
              Case(f"submission_comments#update blank {label}", f"/submission_comments/{cm}", "teacher", "PUT", acc, h, form={"submission_comment": ""}, write=True),
              Case(f"alerts create no param {label}", f"/accounts/{root}/alerts", "admin", "POST", acc, h, form={"x": "1"}, write=True),
              Case(f"alerts update no param bad id {label}", f"/accounts/{root}/alerts/999", "admin", "PUT", acc, h, form={"x": "1"}, write=True)]
    c += [Case("submission_comments#update refused", f"/submission_comments/{cm}", "s2", "PUT", BROWSERISH, XHR, form={"x": "1"}, write=True),
          Case("assignments#create logged out", f"/courses/{crs}/assignments", None, "POST", BROWSERISH, XHR, form={"x": "1"}, write=True),
          Case("blackout bulk_update no param", f"/api/v1/courses/{crs}/blackout_dates", "teacher", "PUT", form={"x": "1"}, write=True),
          Case("blackout bulk_update scalar", f"/api/v1/courses/{crs}/blackout_dates", "teacher", "PUT", form={"blackout_dates": "x"}, write=True),
          Case("blackout bulk_update refused", f"/api/v1/courses/{crs}/blackout_dates", "s1", "PUT", form={"x": "1"}, write=True)]
    return c


def sorts(s):
    """ICU-collated orders over mixed-script names."""
    crs, root, t = s["course"], s["root"], s["teacher"]
    c = pages("lti_apps", f"/api/v1/courses/{crs}/lti_apps/launch_definitions?placements[]=course_navigation", "teacher", 5, tokens=("first",))
    c += pages("lti_apps index", f"/api/v1/courses/{crs}/lti_apps", "teacher", 5, tokens=("first",))
    for q in ("", "?sort=username", "?sort=username&order=desc", "?sort=name", "?sort=name&order=desc"):
        c.append(Case(f"account users{q}", f"/api/v1/accounts/{root}/users{q}{'&' if q else '?'}per_page=100", "admin"))
    c += [Case("manageable_courses", f"/users/{t}/manageable_courses", "teacher"),
          Case("manageable_courses term", f"/users/{t}/manageable_courses?term=o", "teacher"),
          Case("manageable_courses refused", f"/users/{t}/manageable_courses", "s1"),
          Case("outcomes list", f"/courses/{crs}/outcomes/list", "teacher")]
    return c


def accepts(s):
    """Browser-like Accept without XHR answers as HTML would (Rails ignores
    it); each path also runs with plain HTML and JSON Accepts as baselines."""
    crs, root = s["course"], s["root"]
    paths = [("question_banks", f"/courses/{crs}/question_banks", "teacher"),
             ("modules", f"/courses/{crs}/modules", "teacher"),
             ("conversations", "/conversations", "s1"),
             ("admins", f"/accounts/{root}/admins", "admin"),
             ("rate_limiting", f"/accounts/{root}/rate_limiting", "admin"),
             ("notifications", "/profile/communication", "s1")]
    c = []
    for name, path, who in paths:
        for label, h in (("plain", {}), ("xhr", XHR)):
            c += [Case(f"{name} html {label}", path, who, accept=HTML, headers=h),
                  Case(f"{name} browserish {label}", path, who, accept=BROWSERISH, headers=h),
                  Case(f"{name} json-only {label}", path, who, accept="application/json", headers=h)]
    return c


SETS = {"bookmarks": bookmarks, "errors": errors, "sorts": sorts, "accepts": accepts}
