"""Gate 1 case sets for wave 24 dashboard (rust/scripts/notify-c/diff.py, CASES_DIR=this dir).
run.sh SET: main, writes, kaltura, brand, todo (all on seed.rb, W24_SET=SET)."""
import importlib.util, os
_spec = importlib.util.spec_from_file_location(
    "calendar_notify_cases", os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "calendar-notify", "cases.py"))
_cn = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(_cn)
Case, NOW = _cn.Case, _cn.NOW

J = {"Accept": "application/json"}
H = {"Accept": "text/html"}
X = {"Accept": "text/html", "X-Requested-With": "XMLHttpRequest"}

def pages(s):
    out = []
    for who in ("s1", "fr", "teacher", "admin", "obs", "outsider", None):
        out.append(Case(f"dashboard {who}", "/", who, headers=H))
        out.append(Case(f"sidebar {who}", "/dashboard-sidebar", who, headers=X))
    for obs in (str(s["s1"]), "sis_user_id:SIS-S1", "self", f"{s['s1']}abc", "999999", "%20"):
        out.append(Case(f"sidebar obs observed={obs!r}", f"/dashboard-sidebar?observed_user_id={obs}", "obs", headers=X))
        out.append(Case(f"stream_items obs observed={obs!r}", f"/dashboard/stream_items?observed_user_id={obs}", "obs", headers=X))
    out += [Case("dashboard redirect s1", "/dashboard", "s1", headers=H),
            Case("dashboard redirect logged out", "/dashboard", None, headers=H)]
    return out

def apis(s):
    out = []
    for uid in ("self", str(s["s1"]), "sis_user_id:SIS-S1", f"{s['s1']}abc", "999999"):
        for who in ("s1", "outsider"):
            out.append(Case(f"positions {uid} {who}", f"/api/v1/users/{uid}/dashboard_positions", who, headers=J))
        out.append(Case(f"history {uid}", f"/api/v1/users/{uid}/history", "s1", headers=J))
        out.append(Case(f"missing {uid}", f"/api/v1/users/{uid}/missing_submissions?course_ids[]=sis_course_id:SIS-C1&course_ids[]=999999&course_ids[]={s['c2']}", "s1", headers=J))
    out.append(Case("missing logged out", f"/api/v1/users/self/missing_submissions", None, headers=J))
    for obs in (str(s["s1"]), "sis_user_id:SIS-S1", f"{s['s1']}x"):
        out.append(Case(f"missing observed {obs}", f"/api/v1/users/self/missing_submissions?observed_user_id={obs}", "obs", headers=J))
        out.append(Case(f"planner items observed {obs}", f"/api/v1/planner/items?observed_user_id={obs}&start_date=2026-11-01&end_date=2027-01-31", "obs", headers=J))
    for cid in (str(s["c1"]), "sis_course_id:SIS-C1", f"{s['c1']}abc", "999999"):
        out.append(Case(f"nickname {cid}", f"/api/v1/users/self/course_nicknames/{cid}", "s1", headers=J))
        out.append(Case(f"course stream summary {cid}", f"/api/v1/courses/{cid}/activity_stream/summary", "s1", headers=J))
    for codes in ([f"course_{s['c1']}"], [f"course_{s['c1']}abc"], ["course_"], [f"group_{s['g1']}", f"user_{s['s1']}"],
                  [f"Course_{s['c1']}"], [f"courses_{s['c1']}"], [f"account_{s['root']}"], ["course_99999999999999999999"], [f"course_%20{s['c1']}"]):
        q = "&".join(f"context_codes[]={c}" for c in codes)
        out.append(Case(f"planner items {codes}", f"/api/v1/planner/items?{q}&start_date=2026-11-01&end_date=2027-01-31", "s1", headers=J))
        out.append(Case(f"planner notes {codes}", f"/api/v1/planner_notes?{q}", "s1", headers=J))
        out.append(Case(f"all_ungraded {codes}", f"/api/v1/planner/items?filter=all_ungraded_todo_items&{q}", "teacher", headers=J))
    for nid in (str(s["note"]), f"{s['note']}abc", "abc", "999999"):
        out.append(Case(f"note show {nid}", f"/api/v1/planner_notes/{nid}", "s1", headers=J))
        out.append(Case(f"override show {nid}", f"/api/v1/planner/overrides/{s['ovr'] if nid == str(s['note']) else nid}", "s1", headers=J))
    A = "/api/v1/users/self/activity_stream"
    for q in (f"submission_user_id={s['s1']}", "submission_user_id=abc", "submission_user_id=", f"submission_user_id[]={s['s1']}",
              "submission_user_id[]=1&submission_user_id[]=2", "submission_user_id[a]=1", f"asset_type=Submission&submission_user_id={s['s1']}",
              "submission_user_id[]="):
        out.append(Case(f"activity stream {q}", f"{A}?{q}", "teacher", headers=J))
    out.append(Case("activity stream s1", A, "s1", headers=J))
    out.append(Case("activity stream logged out", A, None, headers=J))
    return out

def main(s):
    return pages(s) + apis(s)

def writes(s):
    N = "/api/v1/planner_notes"
    out = []
    for cid in ("", str(s["c1"]), "abc", f"{s['c1']}x", "sis_course_id:SIS-C1", "999999"):
        out.append(Case(f"note create course_id={cid!r}", N, "s1", "POST", J, {"title": "n", "todo_date": "2026-12-12", "course_id": cid}, True))
    for cid in ("", str(s["c1"]), "abc", str(s["c2"])):
        out.append(Case(f"note update course_id={cid!r}", f"{N}/{s['note']}", "s1", "PUT", J, {"course_id": cid, "title": "t2"}, True))
        out.append(Case(f"note2 update course_id={cid!r}", f"{N}/{s['note2']}", "s1", "PUT", J, {"course_id": cid}, True))
    out.append(Case("note update abc id", f"{N}/{s['note']}abc", "s1", "PUT", J, {"title": "x"}, True))
    out.append(Case("note delete abc id", f"{N}/abc", "s1", "DELETE", J, {}, True))
    out.append(Case("note delete", f"{N}/{s['note2']}", "s1", "DELETE", J, {}, True))
    for pid in (str(s["a_plain"]), f"{s['a_plain']}abc", "abc"):
        out.append(Case(f"override create plannable_id={pid}", "/api/v1/planner/overrides", "s1", "POST", J,
                        {"plannable_type": "assignment", "plannable_id": pid, "marked_complete": "true"}, True))
    for who in ("s1", "teacher"):
        out.append(Case(f"override create module done {who}", "/api/v1/planner/overrides", who, "POST", J,
                        {"plannable_type": "assignment", "plannable_id": str(s["a_mod"]), "marked_complete": "true"}, True))
    for mc in ("false", "true"):
        out.append(Case(f"override update module marked_complete={mc}", f"/api/v1/planner/overrides/{s['ovr_mod']}", "s1", "PUT", J,
                        {"marked_complete": mc}, True))
    F = "/api/v1/users/self/favorites"
    for cid in (str(s["c1"]), "sis_course_id:SIS-C1", f"{s['c1']}abc", "999999"):
        out.append(Case(f"favorite add course {cid}", f"{F}/courses/{cid}", "s1", "POST", J, {}, True))
        out.append(Case(f"favorite remove course {cid}", f"{F}/courses/{cid}", "s1", "DELETE", J, {}, True))
        out.append(Case(f"nickname set {cid}", f"/api/v1/users/self/course_nicknames/{cid}", "s1", "PUT", J, {"nickname": "Bio"}, True))
    for gid in (str(s["g1"]), "sis_group_id:SIS-G1", "abc"):
        out.append(Case(f"favorite add group {gid}", f"{F}/groups/{gid}", "s1", "POST", J, {}, True))
    for uid in ("self", "sis_user_id:SIS-S1", "abc"):
        out.append(Case(f"positions set {uid}", f"/api/v1/users/{uid}/dashboard_positions", "s1", "PUT", J,
                        {f"dashboard_positions[course_{s['c1']}]": "2"}, True))
    T = "/api/v1/users/self/todo"
    for asset in (f"assignment_{s['a_plain']}", f"quizzes:quiz_{s['a_quiz']}", "assignment_", "assignment_abc", "foo_1", "assignment"):
        out.append(Case(f"ignore todo {asset}", f"{T}/{asset}/submitting", "s1", "DELETE", J, {}, True))
    for sid in (str(s["si"]), f"{s['si']}abc", "abc"):
        out.append(Case(f"ignore stream item {sid}", f"/api/v1/users/self/activity_stream/{sid}", "s1", "DELETE", J, {}, True))
    out.append(Case("note create logged out", N, None, "POST", J, {"title": "n"}, True))
    return out

def kaltura(s):
    return [Case(f"sidebar kaltura {who}", "/dashboard-sidebar", who, headers=X) for who in ("s1", "obs")] + \
           [Case("sidebar kaltura observed", f"/dashboard-sidebar?observed_user_id={s['s1']}", "obs", headers=X)]

def brand(s):
    return [Case(f"sidebar brand {who}", "/dashboard-sidebar", who, headers=X) for who in ("s1", "teacher", "admin")]

def todo(s):
    T = "/api/v1/users/self/todo?include[]=ungraded_quizzes"
    return [Case(f"todo quizzes {name} {who}", T, who, headers={"Accept": acc})
            for name, acc in (("jsonapi", "application/vnd.api+json"), ("json", "application/json"))
            for who in ("s1", "teacher")] + \
        [Case(f"todo grading_counts {who}", "/api/v1/users/self/todo?include[]=grading_counts", who, headers=J)
         for who in ("teacher", "temp", "admin")]

SETS = {"todo": todo, "main": main, "writes": writes, "kaltura": kaltura, "brand": brand}
