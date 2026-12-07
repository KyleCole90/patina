"""Gate 1 case sets for w19 sentinels-c, on the sentinels-b seed (errors2's
seed plus extras). Every case is a write case, so the full DB is diffed
after each side."""
import importlib.util, os, sys
_DIR = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
_spec = importlib.util.spec_from_file_location("sentinels_b_cases", os.path.join(_DIR, "sentinels-b", "cases.py"))
_prev = importlib.util.module_from_spec(_spec)
_self = sys.modules.get(__name__)
_spec.loader.exec_module(_prev)
sys.modules["cases"] = _self
Case = _prev.Case
SETS = dict(_prev.SETS)
JSON = "application/json"
ALL = dict(who=["teacher", "s1", "outsider", None], xhr=True)


def each(reqs, **kw):
    return _prev.each(reqs, **kw)


def x404(s):
    """Explicit `render template: "shared/errors/404_message"` sites."""
    c, m = s["course"], s["m_plain"]
    return each([
        ("GET", f"/courses/{c}/modules/{m}/items_html", None),
        ("GET", f"/courses/{c}/modules/999999/items_html", None),
        ("GET", f"/courses/{c}/modules/{m}/module_html", None),
        ("GET", f"/courses/{c}/modules/bulk_items_html?module_ids[]={m}", None),
        ("GET", f"/courses/{c}/modules/items/{s['t_plain']}/choose", None),
        ("GET", f"/courses/{c}/modules/items/{s['t_plain_asg']}/choose", None),
        ("GET", f"/courses/{c}/modules/items/{s['t_plain']}/edit_mastery_paths", None),
        ("GET", "/epub_exports", None),
        ("GET", f"/api/v1/courses/{c}/web_zip_exports", None, JSON),
        ("GET", f"/api/v1/courses/{c}/web_zip_exports/1", None, JSON),
        ("GET", "/api/v1/epub_exports", None, JSON),
    ], **ALL)


SETS["x404"] = x404


def env401(s):
    """401 pages after a before_action's `js_env`."""
    c, o = s["course"], s["outcome"]
    return each([
        ("GET", f"/courses/{c}/outcomes", None),
        ("GET", f"/courses/{c}/outcomes/{o}", None),
        ("GET", f"/accounts/{s['root']}/outcomes", None),
        ("GET", f"/accounts/{s['root']}/outcomes/{s['acct_outcome']}", None),
    ], who=["admin", "teacher", "s1", None], xhr=True)


SETS["env401"] = env401


def limit_user(s):
    """courses#limit_user: `@context.users.find` keeps rejected enrollments."""
    c = s["course"]
    return each([
        ("POST", f"/courses/{c}/limit_user_grading/{s['rejected_id']}", {"limit": "1"}),
        ("POST", f"/courses/{c}/limit_user_grading/{s['s1_id']}", {"limit": "1"}),
        ("POST", f"/courses/{c}/limit_user_grading/{s['outsider_id']}", {"limit": "1"}),
    ], who=["teacher", "admin", "s1", None], xhr=True)


SETS["limit_user"] = limit_user


LP_BAD = [
    {"late_submission_deduction": 150},
    {"missing_submission_deduction": -1, "late_submission_minimum_percent": 101, "late_submission_deduction": 100.5},
    {"late_submission_interval": "week"},
    {"late_submission_interval": "week", "late_submission_deduction": -0.5},
    {"late_submission_deduction": "150"},
    {"late_submission_deduction": "-2.5"},
    {"late_submission_deduction": "abc"},
    {"late_submission_deduction": ""},
    {"late_submission_interval": ""},
    {"late_submission_deduction": 10, "late_submission_interval": "hour"},
]


def late_policy(s):
    """LatePolicy validation errors (`render json: errors, status: 422`)."""
    out = []
    for i, body in enumerate(LP_BAD):
        for who in ["teacher", "s1"]:
            out.append(Case(f"create {i} {who}", f"/api/v1/courses/{s['course']}/late_policy", who, "POST",
                            accept=JSON, json_body={"late_policy": body}, write=True))
            out.append(Case(f"update {i} {who}", f"/api/v1/courses/{s['course3']}/late_policy", who, "PATCH",
                            accept=JSON, json_body={"late_policy": body}, write=True))
    return out


SETS["late_policy"] = late_policy


LONG = "x" * 256


def eportfolio(s):
    """ePortfolio, category and entry name length validations (s1 owns the folio)."""
    ep, cat = s["ep"], s["ep_cat"]
    out = []
    reqs = [
        ("POST", "/eportfolios", {"eportfolio[name]": LONG}),
        ("PUT", f"/eportfolios/{ep}", {"eportfolio[name]": LONG}),
        ("POST", f"/eportfolios/{ep}/categories", {"eportfolio_category[name]": LONG}),
        ("PUT", f"/eportfolios/{ep}/categories/{cat}", {"eportfolio_category[name]": LONG}),
        ("POST", f"/eportfolios/{ep}/entries", {"eportfolio_entry[name]": LONG, "eportfolio_entry[eportfolio_category_id]": str(cat)}),
        ("PUT", f"/eportfolios/{ep}/entries/{s['ep_entry']}", {"eportfolio_entry[name]": LONG}),
    ]
    for method, path, form in reqs:
        for accept, tag in [(JSON, "json"), (_prev._prev.HTML if hasattr(_prev._prev, "HTML") else "text/html", "html")]:
            out.append(Case(f"{method} {path} s1 {tag}", path, "s1", method, accept=accept, form=form, write=True))
    return out


SETS["eportfolio"] = eportfolio


def raises(s):
    """Sites where Rails raises before any write (500 + ErrorReport)."""
    c, a = s["course"], s["asg_open"]
    out = []
    for i, body in enumerate([{}, {"plannable_type": "bogus", "plannable_id": 1}, {"plannable_type": "assignment"},
                              {"plannable_type": ""}]):
        out.append(Case(f"planner override {i}", "/api/v1/planner/overrides", "s1", "POST", accept=JSON,
                        json_body=body, write=True))
    for i, body in enumerate([{"dashboard_positions": {f"course_{c}": [1]}},
                              {"dashboard_positions": {f"course_{c}": {"a": 1}}},
                              {"dashboard_positions": {f"course_{c}": None}},
                              {"dashboard_positions": {f"course_{c}": True}},
                              {"dashboard_positions": {f"course_{c}": False}},
                              {"dashboard_positions": {"course_999999": [1]}},
                              {"dashboard_positions": {f"course_{c}": 2, f"course_{s['course2']}": [1]}}]):
        out.append(Case(f"dashboard_positions {i}", "/api/v1/users/self/dashboard_positions", "s1", "PUT",
                        accept=JSON, json_body=body, write=True))
    out.append(Case("public_feed private", f"/eportfolios/{s['ep']}.atom", None, "GET", accept="*/*", write=True))
    out.append(Case("public_feed private s1", f"/eportfolios/{s['ep']}.atom", "s1", "GET", accept="*/*", write=True))
    for accept, tag in [(JSON, "json"), ("text/html", "html")]:
        out.append(Case(f"delete_peer_review unknown {tag}", f"/courses/{c}/assignments/{a}/peer_reviews/999999",
                        "teacher", "DELETE", accept=accept, write=True))
        out.append(Case(f"delete_peer_review unknown {tag} xhr", f"/courses/{c}/assignments/{a}/peer_reviews/999999",
                        "teacher", "DELETE", accept=accept, headers={"X-Requested-With": "XMLHttpRequest"}, write=True))
    return out


SETS["raises"] = raises


def accounts(s):
    """Account pages that now reuse the account row `page_account` loaded."""
    out = []
    for a in [s["root"], "self", "999999", "abc"]:
        out += each([
            ("GET", f"/accounts/{a}/admin_tools", None),
            ("GET", f"/accounts/{a}", None),
            ("GET", f"/accounts/{a}/users", None),
            ("GET", f"/accounts/{a}/permissions", None),
            ("GET", f"/accounts/{a}/theme_editor", None),
            ("GET", f"/accounts/{a}/reports_tab", None),
            ("GET", f"/accounts/{a}/reports", None),
            ("GET", f"/accounts/{a}/users/{s['s1_id']}/delete", None),
        ], who=["admin", "teacher", None], xhr=False)
    return out


SETS["accounts"] = accounts


def front_page(s):
    """wiki_pages#front_page 401 when the course has no front page."""
    return each([
        ("GET", f"/courses/{s[k]}/pages", None) for k in ["course", "course2", "course3"]
    ] + [
        ("GET", f"/courses/{s[k]}/wiki", None) for k in ["course", "course2", "course3"]
    ], who=["teacher", "s1", "outsider", None], xhr=True)


SETS["front_page"] = front_page
