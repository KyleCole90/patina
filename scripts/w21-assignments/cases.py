"""Gate 1 cases for w21 assignments Batch 1."""
import importlib.util, os
_spec = importlib.util.spec_from_file_location(
    "timeparse_cases",
    os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "timeparse", "cases.py"),
)
_tp = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(_tp)
Case, JSON_H = _tp.Case, _tp.JSON_H


def b1(s):
    out = []
    # 1. A2 observer & non-student & custom grading standard
    a2c, a2a = s["a2c"], s["a2_asg"]
    for who in ["obs_unassoc", "obs_linked", "obs_multi", "stu", "stu_inv", "teach", "other"]:
        out.append(Case(f"a2 show {who}", f"/courses/{a2c}/assignments/{a2a}", who))
    out.append(Case("a2 obs_unassoc param", f"/courses/{a2c}/assignments/{a2a}?assignments_2=1", "obs_unassoc"))
    # Custom grading standard: index, show A2, edit (v2 & v1), concluded course edit
    gs_c = s["gs_c"]
    for who in ["teach", "stu"]:
        out.append(Case(f"gs index {who}", f"/courses/{gs_c}/assignments", who))
        out.append(Case(f"gs show {who}", f"/courses/{gs_c}/assignments/{s['gs_asg']}", who))
    out.append(Case("gs edit v2 teach", f"/courses/{gs_c}/assignments/{s['gs_asg']}/edit", "teach"))
    out.append(Case("gs edit v1 teach", f"/courses/{gs_c}/assignments/{s['gs_v1_asg']}/edit", "teach"))
    out.append(Case("gs edit conc teach", f"/courses/{s['conc_c']}/assignments/{s['conc_asg']}/edit", "teach"))
    # 2. Public access assignments#show
    out.append(Case("pub show anon", f"/courses/{s['pub_c']}/assignments/{s['pub_asg']}", None))
    out.append(Case("pub unpub anon", f"/courses/{s['pub_c']}/assignments/{s['pub_unpub']}", None))
    out.append(Case("priv show anon", f"/courses/{s['priv_c']}/assignments/{s['priv_asg']}", None))
    out.append(Case("priv show other", f"/courses/{s['priv_c']}/assignments/{s['priv_asg']}", "other"))
    # 3. Group-graded download button
    gc = s["gc_c"]
    for a in ["ga_empty", "ga_active", "ga_conc", "ga_ungrp"]:
        out.append(Case(f"grp dl {a} teach", f"/courses/{gc}/assignments/{s[a]}", "teach"))
    out.append(Case("grp dl ga_active stu", f"/courses/{gc}/assignments/{s['ga_active']}", "stu"))
    # 4. Deleted flash, confetti, complex description HTML, syllabus tab disabled & ties
    mc = s["mc"]
    out.append(Case("deleted flash teach", f"/courses/{mc}/assignments/{s['m_del']}", "teach"))
    out.append(Case("deleted flash stu", f"/courses/{mc}/assignments/{s['m_del']}", "stu"))
    out.append(Case("confetti stu", f"/courses/{mc}/assignments/{s['m_desc']}?confetti=true", "stu"))
    out.append(Case("complex desc teach", f"/courses/{mc}/assignments/{s['m_desc']}", "teach"))
    out.append(Case("complex desc stu", f"/courses/{mc}/assignments/{s['m_desc']}", "stu"))
    out.append(Case("syllabus group ties teach", f"/courses/{mc}/assignments/syllabus", "teach"))
    out.append(Case("syllabus tab disabled stu", f"/courses/{s['tab_c']}/assignments/syllabus", "stu"))
    out.append(Case("syllabus tab disabled teach", f"/courses/{s['tab_c']}/assignments/syllabus", "teach"))
    return out


SETS = {"b1": b1}
