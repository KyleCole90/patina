"""Gate 1 cases for w24 assignments."""
import importlib.util, os
_spec = importlib.util.spec_from_file_location(
    "timeparse_cases",
    os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "timeparse", "cases.py"),
)
_tp = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(_tp)
Case, JSON_H = _tp.Case, _tp.JSON_H
HTML_H = {"Accept": "text/html"}


def locale_pages(s):
    out = []
    c = s["course"]
    for who in ["teach", "teach_es", "teach_fr", "stu", None]:
        for key in ["dated", "midnight", "undated"]:
            out.append(Case(f"show {key} {who}", f"/courses/{c}/assignments/{s[key]}", who, headers=HTML_H))
    for who in ["teach", "teach_es", "teach_fr", "dual_es", "stu"]:
        for key in ["upload", "media"]:
            out.append(Case(f"show {key} {who}", f"/courses/{c}/assignments/{s[key]}", who, headers=HTML_H))
    out.append(Case("show dated dual_es", f"/courses/{c}/assignments/{s['dated']}", "dual_es", headers=HTML_H))
    for who in ["teach", "teach_es"]:
        for key in ["tii", "ap_asg", "dated"]:
            out.append(Case(f"edit {key} {who}", f"/courses/{c}/assignments/{s[key]}/edit", who, headers=HTML_H))
    for who in ["teach", "teach_es", "other", None]:
        out.append(Case(f"a2 show {who}", f"/courses/{s['a2']}/assignments/{s['a2_asg']}", who, headers=HTML_H))
        out.append(Case(f"enh show {who}", f"/courses/{s['enh']}/assignments/{s['enh_asg']}", who, headers=HTML_H))
    r2 = {**HTML_H, "X-Canvas-Test-Domain-Root-Account": str(s["root2"])}
    for who in ["r2teach", "r2teach_es", None]:
        out.append(Case(f"enh edit {who}", f"/courses/{s['c2']}/assignments/{s['c2_asg']}/edit", who, headers=r2))
        out.append(Case(f"enh new {who}", f"/courses/{s['c2']}/assignments/new", who, headers=r2))
    return out


SETS = {"locale_pages": locale_pages}
