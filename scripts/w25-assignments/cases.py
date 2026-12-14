"""Gate 1 cases for w25 assignments."""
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
    for key in ["pts_bare", "pts_graded", "pts_pf", "dupes", "dupes_shared"]:
        out.append(Case(f"api destroy {key}", f"/api/v1/courses/{c}/assignments/{s[key]}", "teach", "DELETE", JSON_H, write=True))
    out.append(Case("web destroy pts_graded", f"/courses/{c}/assignments/{s['pts_graded']}", "teach", "DELETE", JSON_H, write=True))
    out.append(Case("api destroy logged out", f"/api/v1/courses/{c}/assignments/{s['pts_bare']}", None, "DELETE", JSON_H, write=True))
    out.append(Case("api destroy outsider", f"/api/v1/courses/{c}/assignments/{s['pts_bare']}", "outsider", "DELETE", JSON_H, write=True))
    out.append(Case("api destroy dupes student", f"/api/v1/courses/{c}/assignments/{s['dupes']}", "stu", "DELETE", JSON_H, write=True))
    return out


def pages(s):
    c, a2 = s["course"], s["a2c"]
    out = []
    out.append(Case("a2 fr plain", f"/courses/{a2}/assignments/{s['a2_asg']}", "fr", headers=HTML_H))
    out.append(Case("a2 fr anon", f"/courses/{a2}/assignments/{s['a2_anon']}", "fr", headers=HTML_H))
    out.append(Case("a2 fr submitted", f"/courses/{a2}/assignments/{s['a2_asg']}?submitted=1", "fr", headers=HTML_H))
    out.append(Case("a2 fr own sub rows", f"/courses/{a2}/assignments/{s['a2_sub']}", "fr", headers=HTML_H, write=True))
    out.append(Case("classic fr full rows", f"/courses/{c}/assignments/{s['full']}", "fr", headers=HTML_H, write=True))
    out.append(Case("teacher dual rows", f"/courses/{c}/assignments/{s['full']}", "frteach", headers=HTML_H, write=True))
    out.append(Case("a2 en plain", f"/courses/{a2}/assignments/{s['a2_asg']}", "a2en", headers=HTML_H))
    out.append(Case("a2 logged out", f"/courses/{a2}/assignments/{s['a2_asg']}", None, headers=HTML_H))
    out.append(Case("a2 outsider", f"/courses/{a2}/assignments/{s['a2_asg']}", "outsider", headers=HTML_H))
    out.append(Case("tool logged out", f"/courses/{c}/assignments/{s['tool_attempts']}", None, headers=HTML_H))
    out.append(Case("peer_reviews student", f"/courses/{c}/assignments/{s['pr_da']}/peer_reviews", "stu", headers=HTML_H))
    out.append(Case("a2 invited fr", f"/courses/{a2}/assignments/{s['a2_asg']}", "inv", headers=HTML_H))
    for k in ("full", "pct", "pf_fr", "fr_locked"):
        out.append(Case(f"classic fr {k}", f"/courses/{c}/assignments/{s[k]}", "fr", headers=HTML_H))
    out.append(Case("classic en full", f"/courses/{c}/assignments/{s['full']}", "stu", headers=HTML_H))
    out.append(Case("teacher fr rubric", f"/courses/{c}/assignments/{s['full']}", "frteach", headers=HTML_H))
    out.append(Case("teacher en rubric", f"/courses/{c}/assignments/{s['full']}", "teach", headers=HTML_H))
    out.append(Case("classic fr stays", f"/courses/{c}/assignments/{s['hw_asg']}", "fr", headers=HTML_H))
    for k in ["tool_attempts", "tool_plain", "tool_future", "tool_past"]:
        out.append(Case(f"student {k}", f"/courses/{c}/assignments/{s[k]}", "stu", headers=HTML_H))
        out.append(Case(f"dual {k}", f"/courses/{c}/assignments/{s[k]}", "dual", headers=HTML_H))
    out.append(Case("teacher tool_attempts", f"/courses/{c}/assignments/{s['tool_attempts']}", "teach", headers=HTML_H))
    out.append(Case("teacher hw", f"/courses/{c}/assignments/{s['hw_asg']}", "teach", headers=HTML_H))
    out.append(Case("student hw", f"/courses/{c}/assignments/{s['hw_asg']}", "stu", headers=HTML_H))
    for k in ["pr_da", "pr_mod"]:
        out.append(Case(f"peer_reviews {k}", f"/courses/{c}/assignments/{s[k]}/peer_reviews", "teach", headers=HTML_H))
    return out


SETS = {"destroys": destroys, "pages": pages}
