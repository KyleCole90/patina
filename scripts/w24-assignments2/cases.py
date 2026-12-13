"""Gate 1 cases for w24 assignments round 2."""
import importlib.util, os
_spec = importlib.util.spec_from_file_location(
    "timeparse_cases",
    os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "timeparse", "cases.py"),
)
_tp = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(_tp)
Case, JSON_H = _tp.Case, _tp.JSON_H
HTML_H = {"Accept": "text/html"}


def destroys(s):
    c = s["course"]
    out = []
    for key in ["plain", "rub", "shared", "booked", "points", "aligned", "topic_asg", "quiz_asg", "graded", "quiz_bare"]:
        out.append(Case(f"api destroy {key}", f"/api/v1/courses/{c}/assignments/{s[key]}", "teach", "DELETE", JSON_H, write=True))
    out.append(Case("api destroy rub student", f"/api/v1/courses/{c}/assignments/{s['rub']}", "stu", "DELETE", JSON_H, write=True))
    out.append(Case("api destroy rub nobody", f"/api/v1/courses/{c}/assignments/{s['rub']}", None, "DELETE", JSON_H, write=True))
    out.append(Case("web destroy checkpoint json", f"/courses/{c}/assignments/{s['cp_sub']}", "teach", "DELETE", JSON_H, write=True))
    out.append(Case("api destroy checkpointed parent", f"/api/v1/courses/{c}/assignments/{s['cp_parent']}", "teach", "DELETE", JSON_H, write=True))
    out.append(Case("web destroy", f"/courses/{c}/assignments/{s['web']}", "teach", "DELETE", HTML_H, write=True))
    return out


def regrades(s):
    c = s["course"]
    out = []
    for key in ["rg_points", "rg_percent", "rg_pass", "rg_letter"]:
        out.append(Case(f"points {key}", f"/api/v1/courses/{c}/assignments/{s[key]}", "teach", "PUT", JSON_H,
                        form={"assignment[points_possible]": "20"}, write=True))
    out.append(Case("type rg_points", f"/api/v1/courses/{c}/assignments/{s['rg_points']}", "teach", "PUT", JSON_H,
                    form={"assignment[grading_type]": "letter_grade"}, write=True))
    out.append(Case("type rg_letter", f"/api/v1/courses/{c}/assignments/{s['rg_letter']}", "teach", "PUT", JSON_H,
                    form={"assignment[grading_type]": "percent"}, write=True))
    out.append(Case("points rg_percent student", f"/api/v1/courses/{c}/assignments/{s['rg_percent']}", "stu", "PUT", JSON_H,
                    form={"assignment[points_possible]": "20"}, write=True))
    return out


SETS = {"destroys": destroys, "regrades": regrades}
