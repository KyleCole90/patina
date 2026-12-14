"""Gate 1 case sets for wave 25 shell-dashboard (diff.py in this dir).
run.sh SET: shard (default shard plus a second one), noshard (no rows)."""
import importlib.util, os
_spec = importlib.util.spec_from_file_location(
    "calendar_notify_cases", os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "calendar-notify", "cases.py"))
_cn = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(_cn)
Case, NOW = _cn.Case, _cn.NOW

J = {"Accept": "application/json"}
H = {"Accept": "text/html"}


def shard_cases(s):
    out = []
    base = s["base"]
    for who in ("admin", "sub_admin", "teacher", "s1", None):
        for path in ("/api/v1/accounts", "/api/v1/accounts?includes[]=global_id", "/api/v1/horizon_accounts",
                     "/api/v1/manageable_accounts", "/api/v1/course_accounts", "/api/v1/manually_created_courses_account",
                     "/api/v1/course_creation_accounts"):
            out.append(Case(f"{path} {who}", path, who, headers=J))
    ids = {"local": s["root"], "self": "self", "sub": s["sub"], "missing shard": 7770000000000000 + s["root"]}
    if base:
        ids["default-shard global"] = base + s["root"]
        ids["second shard"] = s["shard1"] * 10**13 + s["s1_account"]
        ids["second shard short"] = f"{s['shard1']}~{s['s1_account']}"
    for name, aid in ids.items():
        out.append(Case(f"account show {name}", f"/api/v1/accounts/{aid}", "admin", headers=J))
        out.append(Case(f"account courses {name}", f"/api/v1/accounts/{aid}/courses", "admin", headers=J))
        out.append(Case(f"account roles {name}", f"/api/v1/accounts/{aid}/roles", "admin", headers=J))
    for who in ("admin", "sub_admin", "teacher", None):
        for path in (f"/api/v1/audit/authentication/logins/{s['s1_p']}", f"/api/v1/audit/authentication/users/{s['s1']}",
                     f"/api/v1/audit/authentication/accounts/{s['root']}",
                     f"/api/v1/audit/grade_change/courses/{s['c1']}", f"/api/v1/audit/grade_change/students/{s['s1']}",
                     f"/api/v1/audit/grade_change/graders/{s['teacher']}", f"/api/v1/audit/grade_change/assignments/{s['asg']}",
                     f"/api/v1/audit/grade_change?course_id={s['c1']}&student_id={s['s1']}",
                     f"/api/v1/audit/course/courses/{s['c1']}", f"/api/v1/audit/course/accounts/{s['root']}",
                     f"/api/v1/audit/authentication/users/{s['s1']}?per_page=1"):
            out.append(Case(f"audit {path} {who}", path, who, headers=J))
    for who in ("teacher", "s1", None):
        out.append(Case(f"calendar events {who}",
                        f"/api/v1/calendar_events?context_codes[]=course_{s['c1']}&start_date=2026-12-01&end_date=2026-12-31", who, headers=J))
        out.append(Case(f"calendar event {who}", f"/api/v1/calendar_events/{s['ev']}", who, headers=J))
        out.append(Case(f"appointment groups {who}", "/api/v1/appointment_groups?scope=manageable", who, headers=J))
        out.append(Case(f"appointment group {who}", f"/api/v1/appointment_groups/{s['ag']}", who, headers=J))
        out.append(Case(f"calendar page {who}", "/calendar", who, headers=H))
        out.append(Case(f"appointment group edit {who}", f"/appointment_groups/{s['ag']}/edit", who, headers=H))
    for who in ("teacher", "s1", "s2", None):
        out.append(Case(f"conversations {who}", "/api/v1/conversations", who, headers=J))
        out.append(Case(f"conversation {who}", f"/api/v1/conversations/{s['conv']}", who, headers=J))
        out.append(Case(f"conversations page {who}", "/conversations", who, headers=H))
        out.append(Case(f"recipients {who}", f"/api/v1/search/recipients?search=stud&context=course_{s['c1']}", who, headers=J))
        out.append(Case(f"self groups {who}", "/api/v1/users/self/groups", who, headers=J))
        out.append(Case(f"conferences {who}", "/api/v1/conferences", who, headers=J))
        out.append(Case(f"k5 {who}", "/api/v1/show_k5_dashboard", who, headers=J))
    out.append(Case("user_list duplicates", f"/courses/{s['c1']}/user_lists.json", "teacher", "POST", J,
                    {"user_list": "dup@example.com, student.one@example.com", "v2": ""}, True))
    out.append(Case("user_list v1 duplicates", f"/courses/{s['c1']}/user_lists.json", "teacher", "POST", J,
                    {"user_list": "dup@example.com, student.one@example.com"}, True))
    return out


def cookie_cases(s):
    """Pages that called `ensure_web_session_cookie`: no cookie comes in, so
    `load_user` starts a session."""
    out = []
    for who in ("teacher", "s1", None):
        out += [
            Case(f"equation image {who}", "/equation_images/x%5E2", who, headers=H),
            Case(f"error reports {who}", "/error_reports", who, headers=J),
            Case(f"oembed {who}", "/external_content/retrieve/oembed?endpoint=x&url=y", who, headers=J),
            Case(f"block editor {who}", "/block_editors/1", who, headers=H),
            Case(f"career {who}", "/career", who, headers=H),
            Case(f"rubrics search {who}", f"/search/rubrics?q=x&context_code=course_{s['c1']}", who, headers=J),
            Case(f"account users {who}", f"/accounts/{s['root']}/users", who, headers=H),
            Case(f"dashboard {who}", "/", who, headers=H),
            Case(f"course home {who}", f"/courses/{s['c1']}", who, headers=H),
            Case(f"course assignments {who}", f"/courses/{s['c1']}/assignments", who, headers=H),
        ]
    return out


def review_cases(s):
    return [Case(f"dashboard sidebar {who}", "/dashboard-sidebar", who, headers=H) for who in ("teacher", "s1")] + [
        Case(f"course home {who}", f"/courses/{s['c1']}", who, headers=H) for who in ("teacher",)]


def odd_cases(s):
    """Rows only direct SQL makes: the activity stream API, the dashboard's
    stream items, planner notes and items raise as Rails does."""
    out = []
    for who in ("s1", "teacher"):
        out += [
            Case(f"activity stream {who}", "/api/v1/users/self/activity_stream", who, headers=J),
            Case(f"course activity stream {who}", f"/api/v1/courses/{s['c1']}/activity_stream", who, headers=J),
            Case(f"stream items {who}", "/dashboard/stream_items", who, headers={"Accept": "text/html", "X-Requested-With": "XMLHttpRequest"}),
            Case(f"planner notes {who}", "/api/v1/planner_notes", who, headers=J),
            Case(f"planner items {who}", "/api/v1/planner/items?start_date=2026-12-01&end_date=2026-12-31", who, headers=J),
        ]
    if s.get("note"):
        out.append(Case("planner note show", f"/api/v1/planner_notes/{s['note']}", "s1", headers=J))
        out.append(Case("planner note update", f"/api/v1/planner_notes/{s['note']}", "s1", "PUT", J, {"title": "t2"}, True))
    return out


ODD = ["dt_ctx_nil", "dt_ctx_user", "dt_ctx_foo", "dt_ctx_acct", "dt_ctx_user_missing", "dt_ctx_empty", "ann_asset_nil",
       "conv_author_nil", "note_nocourse", "note_foo", "note_user", "note_wiki_nocourse", "note_topic_nocourse",
       "note_quiz_nocourse", "note_ann_nocourse", "anon_pr", "dt_ctxid_nil", "dt_asset_nil", "conv_asset_nil"]

SETS = {
    **{f"odd_{o}": odd_cases for o in ODD},
    **{f"review_{k}": review_cases for k in ("named", "submitted", "anon", "anon_nil", "two", "nodue", "pronouns")},
    "shard": lambda s: shard_cases(s) + cookie_cases(s),
    "noshard": lambda s: shard_cases(s) + cookie_cases(s),
}
