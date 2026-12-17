"""Gate 1 cases for w18 time-yaml (run with timeparse/diff.py, CASES_DIR=here)."""
import importlib.util, os, urllib.parse
_spec = importlib.util.spec_from_file_location("timeparse_cases", os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "timeparse", "cases.py"))
_tp = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(_tp)
Case, JSON_H = _tp.Case, _tp.JSON_H

ADMINS = ["sa_utc", "sa_den", "sa_kol", "sa_ak"]
TIMES = ["2026-11-01 01:30", "2026-11-01 02:30", "2026-11-01", "2026-11-01T07:00:00Z", "2026-11-01T07:00:00+05:30",
         "Nov 1 2026 1am", "1 November", "garbage", "2026-13-45", ""]

def q(**kw):
    return urllib.parse.urlencode(kw, doseq=True)

def parse(s):
    out = []
    tgt, c = s["tgt"], s["course"]
    for who in ADMINS:
        for t in TIMES:
            k = f"{t[:20]!r} {who}"
            out.append(Case(f"page_views start {k}", f"/api/v1/users/{tgt}/page_views?{q(start_time=t, end_time='2026-11-02 03:00')}", who, "GET", JSON_H))
            out.append(Case(f"page_views end {k}", f"/api/v1/users/{tgt}/page_views?{q(end_time=t)}", who, "GET", JSON_H))
            out.append(Case(f"page_views csv {k}", f"/users/{tgt}/page_views.csv?{q(start_time=t)}", who, "GET", {"Accept": "text/csv"}))
            out.append(Case(f"audit auth {k}", f"/api/v1/audit/authentication/users/{tgt}?{q(start_time=t)}", who, "GET", JSON_H))
            out.append(Case(f"audit auth end {k}", f"/api/v1/audit/authentication/users/{tgt}?{q(end_time=t)}", who, "GET", JSON_H))
            t28 = t.replace("2026-11-01", "2026-11-29").replace("Nov 1 ", "Nov 29 ").replace("1 November", "29 November")
            out.append(Case(f"comm_messages {k}", f"/api/v1/comm_messages?{q(user_id=tgt, start_time=t28)}", who, "GET", JSON_H))
            out.append(Case(f"deleted before {k}", f"/api/v1/conversations/deleted?{q(user_id=tgt, deleted_before=t)}", who, "GET", JSON_H))
            out.append(Case(f"deleted after {k}", f"/api/v1/conversations/deleted?{q(user_id=tgt, deleted_after=t)}", who, "GET", JSON_H))
            out.append(Case(f"announcements {k}", f"/api/v1/announcements?{q(**{'context_codes[]': f'course_{c}', 'available_after': t, 'start_date': '2026-10-01'})}", who, "GET", JSON_H))
        out.append(Case(f"deleted none {who}", f"/api/v1/conversations/deleted?{q(user_id=tgt)}", who, "GET", JSON_H))
    # refused and logged out
    for who in ["other", None]:
        out.append(Case(f"page_views {who}", f"/api/v1/users/{tgt}/page_views?{q(start_time='2026-11-01')}", who, "GET", JSON_H))
        out.append(Case(f"deleted {who}", f"/api/v1/conversations/deleted?{q(user_id=tgt, deleted_before='2026-11-01')}", who, "GET", JSON_H))
        out.append(Case(f"audit {who}", f"/api/v1/audit/authentication/users/{tgt}?{q(start_time='2026-11-01')}", who, "GET", JSON_H))
        out.append(Case(f"comm {who}", f"/api/v1/comm_messages?{q(user_id=tgt, start_time='2026-11-01')}", who, "GET", JSON_H))
    out.append(Case("announcements student", f"/api/v1/announcements?{q(**{'context_codes[]': f'course_{c}', 'available_after': '2026-11-01 01:30', 'start_date': '2026-10-01'})}", "tgt", "GET", JSON_H))
    out.append(Case("announcements student bad", f"/api/v1/announcements?{q(**{'context_codes[]': f'course_{c}', 'available_after': 'garbage', 'start_date': '2026-10-01'})}", "tgt", "GET", JSON_H))
    return out

NOTE_TIMES = ["2026-03-08 02:30", "2026-11-01 01:30", "2026-11-01", "2026-11-01T07:00:00+05:30", "Nov 1 2026 1am", "garbage", "2026-13-45", ""]

def notes(s):
    out = []
    root = s["root"]
    rows = "SELECT id, start_at, end_at FROM account_notifications ORDER BY id"
    for who in ADMINS:
        for t in NOTE_TIMES:
            form = {"account_notification[subject]": "S", "account_notification[message]": "m",
                    "account_notification[start_at]": t, "account_notification[end_at]": "2026-12-01 12:00"}
            out.append(Case(f"note create {t!r} {who}", f"/api/v1/accounts/{root}/account_notifications", who, "POST", JSON_H, form, True, rows))
            out.append(Case(f"note update {t!r} {who}", f"/api/v1/accounts/{root}/account_notifications/{s['an']}", who, "PUT", JSON_H,
                            {"account_notification[end_at]": t}, True, rows))
    out.append(Case("note create other", f"/api/v1/accounts/{root}/account_notifications", "other", "POST", JSON_H,
                    {"account_notification[subject]": "S", "account_notification[start_at]": "2026-03-08"}, True, rows))
    return out

def yaml(s):
    out = []
    c, ep = s["course"], s["ep"]
    for who in ["tgt", "other", "sa_den"]:
        out.append(Case(f"eportfolio pages {who}", f"/api/v1/eportfolios/{ep}/pages", who, "GET", JSON_H))
        for e in ["e1", "e2", "e3"]:
            out.append(Case(f"eportfolio entry {e} {who}", f"/eportfolios/{ep}/entries/{s[e]}", who, "GET"))
    out.append(Case("eportfolio pages anon", f"/api/v1/eportfolios/{ep}/pages", None, "GET", JSON_H))
    for who in ["tgt", "other"]:
        out.append(Case(f"profile {who}", "/profile", who, "GET"))
        out.append(Case(f"close note {who}", f"/dashboard/account_notifications/{s['an']}", who, "DELETE", JSON_H, None, True))
    for k in ["c_str", "c_hash", "c_nil", "c_list"]:
        out.append(Case(f"collab destroy {k}", f"/api/v1/courses/{c}/collaborations/{s[k]}", "sa_utc", "DELETE", JSON_H, None, True))
    out.append(Case("collab destroy student", f"/api/v1/courses/{c}/collaborations/{s['c_hash']}", "other", "DELETE", JSON_H, None, True))
    return out

W_TIMES = ["2026-11-01 01:30", "2026-03-08 02:30", "2026-11-01", "2026-11-01T07:00:00+05:30", "garbage", ""]
DUE = ["23:59", "11:30pm", "2026-11-01 01:30", "inherit", "garbage", ""]
NONUTC = ["sa_den", "sa_kol", "sa_ak"]

def writes(s):
    out = []
    c, root = s["course"], s["root"]
    R = {
        "course": f"SELECT id, start_at, conclude_at, settings FROM courses WHERE root_account_id = {root} ORDER BY id",
        "term": "SELECT id, start_at, end_at FROM enrollment_terms ORDER BY id",
        "sec": "SELECT id, start_at, end_at FROM course_sections ORDER BY id",
        "enr": "SELECT id, user_id, start_at, end_at, workflow_state FROM enrollments ORDER BY id",
        "pg": "SELECT id, publish_at, todo_date FROM wiki_pages ORDER BY id",
        "att": "SELECT id, unlock_at, lock_at FROM attachments ORDER BY id",
        "mod": "SELECT id, unlock_at FROM context_modules ORDER BY id",
        "ev": "SELECT id, title, start_at, end_at, workflow_state FROM calendar_events ORDER BY id",
        "gp": "SELECT id, start_date, end_date, close_date FROM grading_periods ORDER BY id",
        "bd": "SELECT id, start_date, end_date, event_title FROM blackout_dates ORDER BY id",
        "ag": "SELECT id, title, workflow_state FROM appointment_groups ORDER BY id",
    }
    for who in NONUTC:
        for t in W_TIMES:
            k = f"{t!r} {who}"
            P = lambda n, path, form, rows, m="PUT": out.append(Case(f"{n} {k}", path, who, m, JSON_H, form, True, R[rows]))
            P("course start", f"/api/v1/courses/{c}", {"course[start_at]": t}, "course")
            P("course end", f"/api/v1/courses/{c}", {"course[end_at]": t}, "course")
            P("term", f"/api/v1/accounts/{root}/terms/{s['term']}", {"enrollment_term[start_at]": t}, "term")
            P("section", f"/api/v1/sections/{s['sec']}", {"course_section[start_at]": t}, "sec")
            P("enroll", f"/api/v1/courses/{c}/enrollments", {"enrollment[user_id]": s["sa_utc"], "enrollment[type]": "TaEnrollment",
              "enrollment[enrollment_state]": "active", "enrollment[start_at]": t}, "enr", "POST")
            P("page publish", f"/api/v1/courses/{c}/pages/{s['pg']}", {"wiki_page[publish_at]": t}, "pg")
            P("page todo", f"/api/v1/courses/{c}/pages/{s['pg']}", {"wiki_page[student_todo_at]": t}, "pg")
            P("utc page publish", f"/api/v1/courses/{s['course_utc']}/pages/{s['pg_utc']}", {"wiki_page[publish_at]": t}, "pg")
            P("utc page todo", f"/api/v1/courses/{s['course_utc']}/pages/{s['pg_utc']}", {"wiki_page[student_todo_at]": t}, "pg")
            P("file unlock", f"/api/v1/files/{s['att']}", {"unlock_at": t}, "att")
            P("module unlock", f"/api/v1/courses/{c}/modules/{s['mod']}", {"module[unlock_at]": t}, "mod")
            P("event update", f"/api/v1/calendar_events/{s['ev']}", {"calendar_event[start_at]": t}, "ev")
            P("event create", "/api/v1/calendar_events", {"calendar_event[context_code]": f"course_{c}", "calendar_event[title]": "N",
              "calendar_event[start_at]": t, "calendar_event[end_at]": "2026-11-02 10:00"}, "ev", "POST")
            P("gp batch", f"/api/v1/grading_period_sets/{s['gps']}/grading_periods/batch_update",
              {"grading_periods[][id]": s["gp"], "grading_periods[][title]": "GP", "grading_periods[][start_date]": t,
               "grading_periods[][end_date]": "2026-12-20 10:00"}, "gp", "PATCH")
            P("blackout", f"/api/v1/courses/{c}/blackout_dates", {"blackout_date[event_title]": "B", "blackout_date[start_date]": t,
              "blackout_date[end_date]": "2026-11-03"}, "bd", "POST")
            P("appt", "/api/v1/appointment_groups", {"appointment_group[context_codes][]": f"course_{c}", "appointment_group[title]": "A",
              "appointment_group[new_appointments][0][]": [t, "2026-11-02 10:00"]}, "ag", "POST")
            out.append(Case(f"courses_api starts_before {k}", f"/api/v1/accounts/{root}/courses?{q(starts_before=t)}", who, "GET", JSON_H))
        for t in DUE:
            out.append(Case(f"due course {t!r} {who}", f"/api/v1/courses/{c}", who, "PUT", JSON_H, {"default_due_time": t}, True, R["course"]))
            out.append(Case(f"due settings {t!r} {who}", f"/api/v1/courses/{c}/settings", who, "PUT", JSON_H, {"default_due_time": t}, True, R["course"]))
    for who in ["other", None]:
        out.append(Case(f"course start {who}", f"/api/v1/courses/{c}", who, "PUT", JSON_H, {"course[start_at]": "2026-11-01"}, True, R["course"]))
        out.append(Case(f"term {who}", f"/api/v1/accounts/{root}/terms/{s['term']}", who, "PUT", JSON_H, {"enrollment_term[start_at]": "2026-11-01"}, True, R["term"]))
        out.append(Case(f"blackout {who}", f"/api/v1/courses/{c}/blackout_dates", who, "POST", JSON_H,
                        {"blackout_date[event_title]": "B", "blackout_date[start_date]": "2026-11-01", "blackout_date[end_date]": "2026-11-03"}, True, R["bd"]))
    for who in ["tgt", "sa_kol", "sa_den", "sa_utc"]:
        out.append(Case(f"profile settings {who}", "/profile/settings", who, "GET"))
    return out

SETS = {"parse": parse, "notes": notes, "yaml": yaml, "writes": writes}


def wide_attributes(s):
    import json
    cases = []
    date = "294275-01-01T12:34:56.123456Z"
    for who, raw in [("sa_den", date), ("sa_den", "-0001-01-01"), ("sa_den", "invalid"),
                     ("other", date), (None, date)]:
        cases.append(Case(f"notification {raw} {who}", f"/api/v1/accounts/{s['root']}/account_notifications",
                          who, "POST", JSON_H, {"account_notification[subject]": "Dates",
                          "account_notification[message]": "Hello", "account_notification[start_at]": raw,
                          "account_notification[end_at]": "294275-02-01T12:00:00Z"}, True))
        body = {"results": [{"passed": "yes", "assessed_at": raw, "links": {"user": str(s["tgt"])}}]}
        cases.append(Case(f"live result {raw} {who}", f"/api/v1/courses/{s['course']}/live_assessments/{s['la']}/results",
                          who, "POST", {**JSON_H, "Content-Type": "application/json"},
                          write=True, raw_body=json.dumps(body)))
    return cases


SETS["wide_attributes"] = wide_attributes


def wide_writes(s):
    cases = []
    c = s["course"]
    for who, date in [("sa_den", "294275-01-01T12:34:56.123456Z"), ("sa_den", "-0001-01-01"),
                      ("other", "294275-01-01"), (None, "294275-01-01")]:
        def add(name, path, params, method="PUT"):
            cases.append(Case(f"{name} {date} {who}", f"/api/v1/{path}", who, method, JSON_H, params, True))
        add("period", f"grading_period_sets/{s['gps']}/grading_periods/batch_update",
            {"grading_periods[][id]": s["gp"], "grading_periods[][title]": "GP",
             "grading_periods[][start_date]": date, "grading_periods[][end_date]": "294275-02-01T00:00:00Z",
             "grading_periods[][close_date]": "294275-02-02T00:00:00Z"}, "PATCH")
        cases.append(Case(f"prefill {date} {who}", f"/courses/{c}/assignments/new?{q(due_at=date)}", who))
        add("module", f"courses/{c}/modules/{s['mod']}", {"module[unlock_at]": date})
        add("page", f"courses/{c}/pages/{s['pg']}", {"wiki_page[publish_at]": date, "wiki_page[student_todo_at]": date})
        add("file", f"files/{s['att']}", {"unlock_at": date})
        add("course", f"courses/{c}", {"course[start_at]": date})
        add("term", f"accounts/{s['root']}/terms/{s['term']}", {"enrollment_term[start_at]": date})
        add("section", f"sections/{s['sec']}", {"course_section[start_at]": date})
        add("enrollment", f"courses/{c}/enrollments", {"enrollment[user_id]": s["sa_utc"],
            "enrollment[type]": "TaEnrollment", "enrollment[enrollment_state]": "active",
            "enrollment[start_at]": date}, "POST")
    return cases


SETS["wide_writes"] = wide_writes


def wide_calendar(s):
    cases = []
    c = s["course"]
    api = "/api/v1/calendar_events"
    web = f"/courses/{c}/calendar_events"
    for who, year in [("sa_den", "294275"), ("sa_den", "-0001"), ("other", "294275"), (None, "294275")]:
        start = f"{year}-01-01T12:34:56.123456Z"
        end = f"{year}-01-01T13:34:56.123456Z"

        def add(name, path, form, method="POST"):
            cases.append(Case(f"{name} {year} {who}", path, who, method, JSON_H, form, True))

        times = {"calendar_event[start_at]": start, "calendar_event[end_at]": end}
        event = {"calendar_event[context_code]": f"course_{c}", "calendar_event[title]": "Wide"}
        add("new event", api, {**event, **times})
        add("move event", f"{api}/{s['ev']}", times, "PUT")
        add("new web event", web, {**event, **times})
        add("move web event", f"{web}/{s['ev']}", times, "PUT")
        add("appointment", "/api/v1/appointment_groups",
            {"appointment_group[context_codes][]": f"course_{c}", "appointment_group[title]": "Wide",
             "appointment_group[new_appointments][0][]": [start, end]})
        add("conference", f"/courses/{c}/conferences",
            {f"user[{s['sa_den']}]": "1", "web_conference[title]": "Wide", "web_conference[conference_type]": "BigBlueButton",
             "web_conference[start_at]": start, "web_conference[duration]": "60"})
        if who == "sa_den":
            add("section event", api, {**event,
                "calendar_event[child_event_data][0][context_code]": f"course_section_{s['sec']}",
                "calendar_event[child_event_data][0][start_at]": start,
                "calendar_event[child_event_data][0][end_at]": end})
            add("all day", api, {**event, "calendar_event[start_at]": f"{year}-01-02", "calendar_event[all_day]": "1"})
    return cases


SETS["wide_calendar"] = wide_calendar


def wide_assignments(s):
    cases = []
    c = s["course"]
    api = f"/api/v1/courses/{c}"
    for who, year in [("sa_den", "294275"), ("sa_den", "-0001"), ("other", "294275"), (None, "294275")]:
        start = f"{year}-01-01T12:34:56.123456Z"
        end = f"{year}-01-02T13:34:56.123456Z"

        def add(name, path, form, method="PUT"):
            cases.append(Case(f"{name} {year} {who}", path, who, method, JSON_H, form, True))

        add("wiki dates", f"{api}/pages/{s['pg']}/date_details", {"unlock_at": start, "lock_at": end})
        add("quiz dates", f"{api}/quizzes/{s['survey']}/date_details", {"unlock_at": start, "due_at": end})
        add("topic dates", f"{api}/discussion_topics/{s['topic']}/date_details", {"unlock_at": start, "lock_at": end})
        add("topic edit", f"{api}/discussion_topics/{s['topic']}",
            {"delayed_post_at": start, "lock_at": end, "todo_date": end})
        add("checkpoint", f"{api}/discussion_topics/{s['checkpoint']}/date_details",
            {"reply_to_topic_due_at": start, "required_replies_due_at": end})
        add("calendar assignment", f"/api/v1/calendar_events/assignment_{s['assignment']}",
            {"calendar_event[start_at]": start})
        add("web assignment", f"/courses/{c}/assignments",
            {"assignment[name]": "Essay", "assignment[unlock_at]": start, "assignment[due_at]": end}, "POST")
    return cases


SETS["wide_assignments"] = wide_assignments
