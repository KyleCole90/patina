"""Gate 1 case sets for grading-a, on top of courses-a's (and fuc-tail3's).
Every set has authorized, refused and logged-out requests."""
import importlib.util, os, sys
_DIR = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
_spec = importlib.util.spec_from_file_location("courses_a_cases", os.path.join(_DIR, "courses-a", "cases.py"))
_prev = importlib.util.module_from_spec(_spec)
_self = sys.modules.get(__name__)
_spec.loader.exec_module(_prev)
sys.modules["cases"] = _self
Case = _prev.Case
SETS = dict(_prev.SETS)
JSON_XHR = {"X-Requested-With": "XMLHttpRequest"}
ER_ROWS = lambda s: "SELECT category, message, user_id, request_method FROM error_reports ORDER BY id"


def gb404(s):
    """`require_context` 404s on the gradebook and speedgrader pages."""
    c, a = s["course"], s["asg_open"]
    out = []
    for bad in ["abc", "999999", f"{c}x", "sis_course_id:nope", str(s["gone"])]:
        for p in [f"/courses/{bad}/gradebook", f"/courses/{bad}/gradebook/history", f"/courses/{bad}/gradebook_upload/new",
                  f"/courses/{bad}/gradebook_upload", f"/courses/{bad}/gradebook/submissions_upload/{a}",
                  f"/courses/{bad}/grades", f"/courses/{bad}/gradebook/speed_grader?assignment_id={a}"]:
            for who in ["teacher", "s1", None]:
                out.append(Case(f"gb404 {p} {who}", p, who, accept="text/html", rows=ER_ROWS))
    out.append(Case("gb404 xhr", "/courses/abc/gradebook", "teacher", headers=JSON_XHR, rows=ER_ROWS))
    for p in [f"/courses/{c}/gradebook/history", f"/courses/{c}/gradebook_upload/new", f"/courses/{c}/grades",
              f"/courses/{c}/gradebook/speed_grader?assignment_id={a}"]:
        for who in ["teacher", "s1", None]:
            out.append(Case(f"gb ok {p} {who}", p, who, accept="text/html", rows=ER_ROWS))
    return out


SETS["gb404"] = gb404
