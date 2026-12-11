"""Gate 1 cases for w22 assignments."""
import importlib.util, os
_spec = importlib.util.spec_from_file_location(
    "timeparse_cases",
    os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "timeparse", "cases.py"),
)
_tp = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(_tp)
Case, JSON_H = _tp.Case, _tp.JSON_H


def loc(s):
    out = []
    c, c2 = s["lc"], s["lc2"]
    for a in ["l_plain", "l_dates", "l_sub", "l_rub", "l_tool"]:
        for who in ["teach_es", "stu_es", "teach"]:
            out.append(Case(f"show {a} {who}", f"/courses/{c}/assignments/{s[a]}", who))
        out.append(Case(f"edit {a} teach_es", f"/courses/{c}/assignments/{s[a]}/edit", "teach_es"))
    for who in ["teach_es", "stu_es", "teach", "stu"]:
        out.append(Case(f"a2 show {who}", f"/courses/{c2}/assignments/{s['l2_plain']}", who))
    out.append(Case("a2 edit teach_es", f"/courses/{c2}/assignments/{s['l2_plain']}/edit", "teach_es"))
    out.append(Case("new teach_es", f"/courses/{c}/assignments/new", "teach_es"))
    out.append(Case("show other", f"/courses/{c}/assignments/{s['l_plain']}", "other"))
    out.append(Case("show logged out", f"/courses/{c}/assignments/{s['l_plain']}", None))
    return out


def W(name, path, who, method, form):
    return Case(name, path, who, method, dict(JSON_H), form, True)


def slm(s):
    c, lp, gc = s["sc"], s["lp"], s["gc"]
    a = lambda k: f"/api/v1/courses/{c}/assignments/{s[k]}"
    out = []
    for k in ["s_anon", "s_mod", "s_plain"]:
        out.append(W(f"update due {k}", a(k), "teach", "PUT", {"assignment[due_at]": "2026-05-15T18:00:00Z"}))
        out.append(W(f"lod due {k}", a(k) + "/date_details", "teach", "PUT", {"due_at": "2026-05-16T18:00:00Z"}))
        out.append(W(f"override create {k}", a(k) + "/overrides", "teach", "POST",
                     {"assignment_override[student_ids][]": str(s["stu"]), "assignment_override[due_at]": "2026-05-17T18:00:00Z"}))
        out.append(W(f"duplicate {k}", a(k) + "/duplicate", "teach", "POST", {}))
    out.append(W("override update anon", a("s_anon") + f"/overrides/{s['s_ov']}", "teach", "PUT",
                 {"assignment_override[due_at]": "2026-05-18T18:00:00Z"}))
    out.append(W("override destroy anon", a("s_anon") + f"/overrides/{s['s_ov']}", "teach", "DELETE", {}))
    out.append(W("batch create", f"/api/v1/courses/{c}/assignments/overrides", "teach", "POST",
                 {"assignment_overrides[][assignment_id]": str(s["s_mod"]), "assignment_overrides[][student_ids][]": str(s["stu"]),
                  "assignment_overrides[][due_at]": "2026-05-19T18:00:00Z"}))
    out.append(W("batch update", f"/api/v1/courses/{c}/assignments/overrides", "teach", "PUT",
                 {"assignment_overrides[][id]": str(s["s_ov"]), "assignment_overrides[][assignment_id]": str(s["s_anon"]),
                  "assignment_overrides[][student_ids][]": str(s["stu2"]), "assignment_overrides[][due_at]": "2026-05-20T18:00:00Z"}))
    out.append(W("create anon", f"/api/v1/courses/{c}/assignments", "teach", "POST",
                 {"assignment[name]": "New Anon", "assignment[anonymous_grading]": "1", "assignment[points_possible]": "5",
                  "assignment[due_at]": "2026-05-21T18:00:00Z", "assignment[published]": "1", "assignment[submission_types][]": "online_text_entry"}))
    out.append(W("create plain", f"/api/v1/courses/{c}/assignments", "teach", "POST",
                 {"assignment[name]": "New", "assignment[points_possible]": "5", "assignment[due_at]": "2026-05-01T18:00:00Z",
                  "assignment[published]": "1", "assignment[submission_types][]": "online_text_entry"}))
    la = f"/api/v1/courses/{lp}/assignments/{s['lp_a']}"
    out.append(W("late policy past due", la, "teach", "PUT", {"assignment[due_at]": "2026-05-01T18:00:00Z"}))
    out.append(W("late policy lod past due", la + "/date_details", "teach", "PUT", {"due_at": "2026-05-02T18:00:00Z"}))
    out.append(W("late create past due", f"/api/v1/courses/{lp}/assignments", "teach", "POST",
                 {"assignment[name]": "Late New", "assignment[points_possible]": "5", "assignment[due_at]": "2026-05-01T18:00:00Z",
                  "assignment[published]": "1", "assignment[submission_types][]": "online_text_entry"}))
    out.append(W("duplicate no students", f"/api/v1/courses/{s['dc']}/assignments/{s['d_plain']}/duplicate", "teach", "POST", {}))
    out.append(W("update stu", a("s_anon"), "stu", "PUT", {"assignment[due_at]": "2026-05-15T18:00:00Z"}))
    out.append(W("update logged out", a("s_anon"), None, "PUT", {"assignment[due_at]": "2026-05-15T18:00:00Z"}))
    out.append(W("override create stu", a("s_anon") + "/overrides", "stu", "POST",
                 {"assignment_override[student_ids][]": str(s["stu"]), "assignment_override[due_at]": "2026-05-17T18:00:00Z"}))
    return out


def gp(s):
    gc = s["gc"]
    a = lambda k: f"/api/v1/courses/{gc}/assignments/{s[k]}"
    out = []
    for who in ["teach", "admin"]:
        out.append(W(f"closed name {who}", a("g_closed"), who, "PUT", {"assignment[name]": "Renamed"}))
        out.append(W(f"closed many {who}", a("g_closed"), who, "PUT",
                     {"assignment[name]": "Renamed", "assignment[points_possible]": "20", "assignment[lock_at]": "2026-06-01T00:00:00Z",
                      "assignment[published]": "0", "assignment[description]": "x"}))
        out.append(W(f"closed description {who}", a("g_closed"), who, "PUT", {"assignment[description]": "<p>new</p>"}))
        out.append(W(f"closed due {who}", a("g_closed"), who, "PUT", {"assignment[due_at]": "2026-05-15T18:00:00Z"}))
        out.append(W(f"open due into closed {who}", a("g_open"), who, "PUT", {"assignment[due_at]": "2026-03-10T18:00:00Z"}))
        out.append(W(f"open due within open {who}", a("g_open"), who, "PUT", {"assignment[due_at]": "2026-06-10T18:00:00Z"}))
        out.append(W(f"open points {who}", a("g_open"), who, "PUT", {"assignment[points_possible]": "20"}))
        out.append(W(f"lod closed lock {who}", a("g_closed") + "/date_details", who, "PUT", {"lock_at": "2026-06-01T00:00:00Z"}))
        out.append(W(f"lod closed due {who}", a("g_closed") + "/date_details", who, "PUT", {"due_at": "2026-05-15T18:00:00Z"}))
        out.append(W(f"lod open due {who}", a("g_open") + "/date_details", who, "PUT", {"due_at": "2026-06-11T18:00:00Z"}))
        out.append(W(f"override into closed {who}", a("g_open") + "/overrides", who, "POST",
                     {"assignment_override[student_ids][]": str(s["stu"]), "assignment_override[due_at]": "2026-03-05T18:00:00Z"}))
        out.append(W(f"batch into closed {who}", f"/api/v1/courses/{gc}/assignments/overrides", who, "POST",
                     {"assignment_overrides[][assignment_id]": str(s["g_open"]), "assignment_overrides[][student_ids][]": str(s["stu"]),
                      "assignment_overrides[][due_at]": "2026-03-05T18:00:00Z"}))
        out.append(W(f"create in closed {who}", f"/api/v1/courses/{gc}/assignments", who, "POST",
                     {"assignment[name]": "N", "assignment[due_at]": "2026-03-05T18:00:00Z", "assignment[points_possible]": "5"}))
    out.append(Case("show closed teach", a("g_closed"), "teach", "GET", dict(JSON_H)))
    out.append(W("closed name stu", a("g_closed"), "stu", "PUT", {"assignment[name]": "Renamed"}))
    out.append(W("closed name logged out", a("g_closed"), None, "PUT", {"assignment[name]": "Renamed"}))
    return out


def notify(s):
    c = s["nc"]
    a = lambda k: f"/api/v1/courses/{c}/assignments/{s[k]}"
    out = []
    out.append(W("ov create adhoc", a("n_a") + "/overrides", "teach", "POST",
                 {"assignment_override[student_ids][]": str(s["stu"]), "assignment_override[due_at]": "2026-05-17T18:00:00Z"}))
    out.append(W("ov create adhoc no due", a("n_a") + "/overrides", "teach", "POST",
                 {"assignment_override[student_ids][]": str(s["stu"]), "assignment_override[lock_at]": "2026-05-27T18:00:00Z"}))
    out.append(W("ov create unpublished", a("n_unpub") + "/overrides", "teach", "POST",
                 {"assignment_override[student_ids][]": str(s["stu"]), "assignment_override[due_at]": "2026-05-17T18:00:00Z"}))
    out.append(W("ov update section due", a("n_a") + f"/overrides/{s['n_ov']}", "teach", "PUT",
                 {"assignment_override[due_at]": "2026-05-18T18:00:00Z"}))
    out.append(W("ov update section same minute", a("n_a") + f"/overrides/{s['n_ov']}", "teach", "PUT",
                 {"assignment_override[due_at]": "2026-05-12T18:00:30Z"}))
    out.append(W("ov update section clear due", a("n_a") + f"/overrides/{s['n_ov']}", "teach", "PUT",
                 {"assignment_override[due_at]": ""}))
    out.append(W("ov update ta", a("n_a") + f"/overrides/{s['n_ov']}", "ta", "PUT",
                 {"assignment_override[due_at]": "2026-05-18T18:00:00Z"}))
    out.append(W("batch create", f"/api/v1/courses/{c}/assignments/overrides", "teach", "POST",
                 {"assignment_overrides[][assignment_id]": str(s["n_a"]), "assignment_overrides[][student_ids][]": str(s["stu"]),
                  "assignment_overrides[][due_at]": "2026-05-19T18:00:00Z"}))
    out.append(W("batch update", f"/api/v1/courses/{c}/assignments/overrides", "teach", "PUT",
                 {"assignment_overrides[][id]": str(s["n_ov"]), "assignment_overrides[][assignment_id]": str(s["n_a"]),
                  "assignment_overrides[][due_at]": "2026-05-20T18:00:00Z"}))
    out.append(W("asg update due with overrides", a("n_a"), "teach", "PUT", {"assignment[due_at]": "2026-05-21T18:00:00Z"}))
    out.append(W("asg update notify with overrides", a("n_a"), "teach", "PUT",
                 {"assignment[name]": "Notify Renamed", "assignment[notify_of_update]": "true"}))
    out.append(W("lod due with overrides", a("n_a") + "/date_details", "teach", "PUT", {"due_at": "2026-05-22T18:00:00Z"}))
    out.append(W("lod due with override params", a("n_a") + "/date_details", "teach", "PUT",
                 {"due_at": "2026-05-22T18:00:00Z", "assignment_overrides[][id]": str(s["n_ov"]),
                  "assignment_overrides[][course_section_id]": str(s["nsec"]), "assignment_overrides[][due_at]": "2026-05-23T18:00:00Z"}))
    out.append(W("ov update stu", a("n_a") + f"/overrides/{s['n_ov']}", "stu", "PUT",
                 {"assignment_override[due_at]": "2026-05-18T18:00:00Z"}))
    out.append(W("ov create logged out", a("n_a") + "/overrides", None, "POST",
                 {"assignment_override[student_ids][]": str(s["stu"]), "assignment_override[due_at]": "2026-05-17T18:00:00Z"}))
    return out


SETS = {"loc": loc, "slm": slm, "gp": gp, "notify": notify}
