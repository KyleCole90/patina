"""Gate 1 cases for w20 assignments (run with timeparse/diff.py, CASES_DIR=here)."""
import importlib.util, os
_spec = importlib.util.spec_from_file_location("timeparse_cases", os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "timeparse", "cases.py"))
_tp = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(_tp)
Case, JSON_H = _tp.Case, _tp.JSON_H

ASG = "SELECT id, due_at, unlock_at, lock_at, all_day, all_day_date, only_visible_to_overrides, time_zone_edited, workflow_state FROM assignments ORDER BY id"


def syllabus(s):
    out = []
    for k in ["pub", "auth", "open", "closed"]:
        c = s[f"syl_{k}"]
        for who in [None, "other", "stu", "teach"]:
            out.append(Case(f"syllabus {k} {who}", f"/courses/{c}/assignments/syllabus", who))
    return out


def show(s):
    out = []
    for who in ["teach", "teach_den", "stu", "stu_den", "stu_kol", "stu2", "other"]:
        for a in ["a1", "a2", "a3", "a4"]:
            out.append(Case(f"show {a} {who}", f"/courses/{s['kc']}/assignments/{s[a]}", who))
    for who in ["teach_den", "stu"]:
        out.append(Case(f"show utc course {who}", f"/courses/{s['uc']}/assignments/{s['ua']}", who))
    for who in ["ta", "teach", "stu2"]:
        for a in ["la", "lb", "lc2"]:
            out.append(Case(f"show limited {a} {who}", f"/courses/{s['lc']}/assignments/{s[a]}", who))
    return out


def lod(s):
    out = []
    c = s["dc"]
    base = f"/api/v1/courses/{c}"
    bodies = {
        "invalid due": {"due_at": "garbage"},
        "invalid all": {"due_at": "x", "unlock_at": "2026-05-01", "lock_at": "y"},
        "blank strings": {"due_at": " ", "lock_at": ""},
        "due before unlock": {"due_at": "2026-05-05T12:00:00Z", "unlock_at": "2026-05-06T12:00:00Z"},
        "due after lock": {"due_at": "2026-05-12T12:00:00Z", "lock_at": "2026-05-11T12:00:00Z"},
        "same minute": {"due_at": "2026-05-12T12:00:30Z", "lock_at": "2026-05-12T12:00:00Z"},
        "unlock after lock": {"due_at": "", "unlock_at": "2026-05-09T12:00:00Z", "lock_at": "2026-05-08T12:00:00Z"},
        "move due": {"due_at": "2026-05-15T12:00:00Z"},
        "move due seconds": {"due_at": "2026-05-10T12:00:40Z"},
        "clear due": {"due_at": ""},
    }
    for name, form in bodies.items():
        for a in ["d1", "d2", "d3"]:
            out.append(Case(f"lod asg {a} {name}", f"{base}/assignments/{s[a]}/date_details", "teach", "PUT", JSON_H, form, True, ASG))
    out.append(Case("lod asg overrides odd order", f"{base}/assignments/{s['d1']}/date_details", "teach", "PUT", JSON_H,
                    {"assignment_overrides[][course_section_id]": "", "due_at": "2026-05-10T12:00:00Z"}, True, ASG))
    odd = {"unlock_at": "2026-05-09T12:00:00Z", "lock_at": "2026-05-08T12:00:00Z"}
    out.append(Case("lod page odd order", f"{base}/pages/{s['page']}/date_details", "teach", "PUT", JSON_H, odd, True))
    out.append(Case("lod page garbage", f"{base}/pages/{s['page']}/date_details", "teach", "PUT", JSON_H, {"unlock_at": "garbage"}, True))
    out.append(Case("lod topic odd order", f"{base}/discussion_topics/{s['topic']}/date_details", "teach", "PUT", JSON_H, odd, True))
    out.append(Case("lod survey odd order", f"{base}/quizzes/{s['quiz']}/date_details", "teach", "PUT", JSON_H,
                    {**odd, "due_at": "2026-05-12T12:00:00Z"}, True))
    out.append(Case("lod graded quiz odd order", f"{base}/quizzes/{s['gquiz']}/date_details", "teach", "PUT", JSON_H,
                    {**odd, "due_at": "2026-05-12T12:00:00Z"}, True))
    out.append(Case("lod graded quiz in order", f"{base}/quizzes/{s['gquiz']}/date_details", "teach", "PUT", JSON_H,
                    {"due_at": "2026-05-12T12:00:00Z", "lock_at": "2026-05-13T12:00:00Z"}, True))
    out.append(Case("lod asg student", f"{base}/assignments/{s['d1']}/date_details", "stu", "PUT", JSON_H, {"due_at": "garbage"}, True))
    out.append(Case("lod asg anon", f"{base}/assignments/{s['d1']}/date_details", None, "PUT", JSON_H, {"due_at": "garbage"}, True))
    return out


def periods(s):
    out = []
    for k in ["gpw", "gpu", "gpc"]:
        c = s[k]
        for who in ["teach", "stu", None]:
            out.append(Case(f"syllabus {k} {who}", f"/courses/{c}/assignments/syllabus", who))
        for who in ["teach", "stu"]:
            for a in ["closed", "open"]:
                out.append(Case(f"show {k} {a} {who}", f"/courses/{c}/assignments/{s[f'{k}_{a}']}", who))
                out.append(Case(f"edit {k} {a} {who}", f"/courses/{c}/assignments/{s[f'{k}_{a}']}/edit", who))
            out.append(Case(f"new {k} {who}", f"/courses/{c}/assignments/new", who))
    return out


def peer(s):
    out = []
    c = s["pc"]
    T = "SELECT id, title, due_at, unlock_at, lock_at, peer_reviews, workflow_state, parent_assignment_id, type FROM assignments ORDER BY id"
    bodies = {
        "pr due before unlock": {"assignment[peer_review][due_at]": "2026-05-14T00:00:00Z", "assignment[peer_review][unlock_at]": "2026-05-15T00:00:00Z"},
        "pr due after lock": {"assignment[peer_review][due_at]": "2026-05-16T00:00:00Z", "assignment[peer_review][lock_at]": "2026-05-15T00:00:00Z"},
        "pr unlock after lock": {"assignment[peer_review][unlock_at]": "2026-05-16T00:00:00Z", "assignment[peer_review][lock_at]": "2026-05-15T00:00:00Z"},
        "pr unlock before parent due": {"assignment[peer_review][unlock_at]": "2026-05-05T00:00:00Z"},
        "pr due before parent due": {"assignment[peer_review][due_at]": "2026-05-09T00:00:00Z"},
        "pr due before parent unlock": {"assignment[peer_review][due_at]": "2026-04-09T00:00:00Z"},
        "pr due after parent lock": {"assignment[peer_review][due_at]": "2026-05-21T00:00:00Z"},
        "pr lock after parent lock": {"assignment[peer_review][lock_at]": "2026-05-21T00:00:00Z"},
        "parent unlock after due": {"assignment[unlock_at]": "2026-05-11T00:00:00Z", "assignment[peer_review][due_at]": "2026-05-12T00:00:00Z"},
        "pr ok": {"assignment[peer_review][due_at]": "2026-05-13T00:00:00Z"},
    }
    for name, form in bodies.items():
        for a in ["pa", "pb"]:
            f = {"assignment[peer_reviews]": "true", **form}
            out.append(Case(f"peer {a} {name}", f"/api/v1/courses/{c}/assignments/{s[a]}", "teach", "PUT", JSON_H, f, True, T))
    out.append(Case("peer tool", f"/api/v1/courses/{c}/assignments/{s['pt']}", "teach", "PUT", JSON_H,
                    {"assignment[peer_reviews]": "true", "assignment[peer_review][due_at]": "2026-05-13T00:00:00Z"}, True, T))
    return out


def ovr(s):
    c, long = s["kc"], "x" * 256
    T = "SELECT id, assignment_id, title, set_type, set_id, due_at, workflow_state FROM assignment_overrides ORDER BY id"
    base = f"/api/v1/courses/{c}/assignments"
    return [
        Case("override create long title", f"{base}/{s['a4']}/overrides", "teach", "POST", JSON_H,
             {"assignment_override[student_ids][]": str(s["stu"]), "assignment_override[title]": long}, True, T),
        Case("override create 255 title", f"{base}/{s['a4']}/overrides", "teach", "POST", JSON_H,
             {"assignment_override[student_ids][]": str(s["stu"]), "assignment_override[title]": "y" * 255}, True, T),
        Case("override update long title", f"{base}/{s['a1']}/overrides/{s['ov']}", "teach", "PUT", JSON_H,
             {"assignment_override[title]": long}, True, T),
    ]


def groups(s):
    c, long = s["kc"], "x" * 256
    T = "SELECT id, name, rules, group_weight, position, default_assignment_name, workflow_state FROM assignment_groups ORDER BY id"
    base = f"/api/v1/courses/{c}/assignment_groups"
    forms = {
        "long name": {"name": long},
        "255 name": {"name": "y" * 255},
        "drop too high": {"name": "G", "rules[drop_lowest]": "1"},
        "drop negative and long": {"name": long, "rules[drop_lowest]": "-1", "rules[drop_highest]": "9"},
        "drop ok": {"name": "G", "rules[drop_lowest]": "0"},
    }
    out = []
    for k, f in forms.items():
        out.append(Case(f"group create {k}", base, "teach", "POST", JSON_H, f, True, T))
        out.append(Case(f"group update {k}", f"{base}/{s['kg']}", "teach", "PUT", JSON_H, f, True, T))
    out.append(Case("group update student", f"{base}/{s['kg']}", "stu", "PUT", JSON_H, forms["long name"], True, T))
    return out


def valid(s):
    c, long = s["kc"], "x" * 256
    T = "SELECT id, title, points_possible, allowed_attempts, hide_in_gradebook, omit_from_final_grade, due_at, lock_at, workflow_state, assignment_group_id FROM assignments ORDER BY id"
    G = "SELECT id, name, context_id FROM assignment_groups ORDER BY id"
    base = f"/api/v1/courses/{c}/assignments"
    forms = {
        "points -1": {"assignment[points_possible]": "-1"},
        "points -0.5": {"assignment[points_possible]": "-0.5"},
        "points 1e9": {"assignment[points_possible]": "1000000000"},
        "points 999999999.5": {"assignment[points_possible]": "999999999.5"},
        "blank name": {"assignment[name]": ""},
        "space name": {"assignment[name]": "   "},
        "long name": {"assignment[name]": long},
        "attempts 0": {"assignment[allowed_attempts]": "0"},
        "hide": {"assignment[hide_in_gradebook]": "true"},
        "hide omit": {"assignment[hide_in_gradebook]": "true", "assignment[omit_from_final_grade]": "true", "assignment[points_possible]": "0"},
        "many": {"assignment[points_possible]": "-1", "assignment[allowed_attempts]": "0", "assignment[name]": "", "assignment[hide_in_gradebook]": "true"},
        "dates and long": {"assignment[points_possible]": "-1", "assignment[name]": long, "assignment[due_at]": "2026-06-01T00:00:00Z", "assignment[lock_at]": "2026-05-01T00:00:00Z"},
        "not graded points": {"assignment[points_possible]": "-1", "assignment[submission_types][]": "not_graded"},
        "none attempts": {"assignment[allowed_attempts]": "0", "assignment[submission_types][]": "none"},
    }
    out = []
    for k, f in forms.items():
        out.append(Case(f"valid update {k}", f"{base}/{s['a4']}", "teach", "PUT", JSON_H, f, True, T))
        cf = {"assignment[name]": "New", **f}
        out.append(Case(f"valid create {k}", base, "teach", "POST", JSON_H, cf, True, T))
    out.append(Case("valid create empty course", f"/api/v1/courses/{s['ec']}/assignments", "teach", "POST", JSON_H,
                    {"assignment[name]": "x", "assignment[points_possible]": "-1"}, True, G))
    out.append(Case("valid update student", f"{base}/{s['a4']}", "stu", "PUT", JSON_H, forms["many"], True, T))
    return out


def edit(s):
    return [Case(f"edit kc {a} {who}", f"/courses/{s['kc']}/assignments/{s[a]}/edit", who) for a in ["a1", "a4"] for who in ["teach", "stu"]]


SETS = {"edit": edit, "valid": valid, "groups": groups, "ovr": ovr, "peer": peer, "periods": periods, "syllabus": syllabus, "show": show, "lod": lod}
