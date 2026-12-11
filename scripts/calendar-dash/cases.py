"""Gate 1 case sets for wave 22 calendar-dash (rust/scripts/notify-c/diff.py, CASES_DIR=this dir).
run.sh SET SEED: k5 (seed_k5.rb), cal, inbox, dash (seed.rb)."""
import importlib.util, os
_spec = importlib.util.spec_from_file_location(
    "calendar_notify_cases", os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "calendar-notify", "cases.py"))
_cn = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(_cn)
Case, NOW = _cn.Case, _cn.NOW

J = {"Accept": "application/json"}
H = {"Accept": "text/html"}
X = {"Accept": "application/json", "X-Requested-With": "XMLHttpRequest"}
E = "/api/v1/calendar_events"

def k5(s):
    return [
        Case("k5 dashboard s1 (prefs, limit, account calendars)", "/", "s1", headers=H),
        Case("k5 dashboard s2", "/", "s2", headers=H),
        Case("k5 dashboard observer (sorted observees)", "/", "obs", headers=H),
        Case("k5 dashboard teacher", "/", "teacher", headers=H),
        Case("k5 dashboard outsider", "/", "outsider", headers=H),
        Case("upcoming_events s1", "/api/v1/users/self/upcoming_events", "s1", headers=J),
        Case("upcoming_events teacher", "/api/v1/users/self/upcoming_events", "teacher", headers=J),
        Case("search all_courses xhr", "/search/all_courses", "s1", headers=X),
        Case("search all_courses xhr logged out", "/search/all_courses", None, headers=X),
    ] + feeds(s)

def feeds(s):
    F = "/feeds/calendars/"
    out = []
    for code in [s["c1_feed"], s["s1_feed"]]:
        for suffix, accept in [("", "*/*"), ("", None), ("", "text/html,application/xhtml+xml,*/*;q=0.8"),
                               ("", "application/atom+xml"), ("", "application/xml, text/calendar, application/atom+xml"),
                               (".json", "*/*"), (".html", "*/*"), (".ICS", "*/*"), (".ics.x", "*/*"), (".", "*/*"),
                               (".ics", "*/*"), (".atom", "*/*")]:
            h = {"Accept": "" if accept is None else accept}
            out.append(Case(f"feed {code[:6]}{suffix} [{accept}]", F + code + suffix, None, headers=h, write=True))
    out.append(Case("feed bogus.json", F + "course_bogus.json", None, headers={"Accept": "*/*"}))
    out.append(Case("feed user .json logged in", F + s["s1_feed"] + ".json", "s1", headers={"Accept": "*/*"}, write=True))
    return out

def cal(s):
    ev = lambda **kw: {f"calendar_event[{k}]": v for k, v in kw.items()}
    ag = lambda **kw: {f"appointment_group[{k}]": v for k, v in kw.items()}
    A = "/api/v1/appointment_groups"
    c = f"course_{s['c1']}"
    return [
        Case("POST rrule without start_at", E, "teacher", "POST", J, {**ev(context_code=c, title="x", rrule="FREQ=WEEKLY;INTERVAL=1;COUNT=3")}, True),
        Case("POST rrule without start_at with end_at", E, "teacher", "POST", J,
             {**ev(context_code=c, title="x", end_at="2026-12-20T10:00:00Z", rrule="FREQ=DAILY;INTERVAL=2;COUNT=2")}, True),
        Case("POST rrule without start_at student", E, "s1", "POST", J, {**ev(context_code=c, rrule="FREQ=WEEKLY;INTERVAL=1;COUNT=3")}, True),
        Case("POST AG context teacher", E, "teacher", "POST", J,
             ev(context_code=f"appointment_group_{s['mc_ag']}", start_at="2027-01-10T15:00:00Z", end_at="2027-01-10T16:00:00Z"), True),
        Case("POST AG context student", E, "s1", "POST", J, ev(context_code=f"appointment_group_{s['mc_ag']}"), True),
        Case("POST AG context logged out", E, None, "POST", J, ev(context_code=f"appointment_group_{s['mc_ag']}"), True),
    ] + [
        Case(f"AG create sub {sc}{' publish' if pub else ''}", A, "teacher", "POST", J,
             {**ag(title="T", **{"context_codes][": c, "sub_context_codes][": sc}), **({"appointment_group[publish]": "1"} if pub else {})}, True)
        for sc in ("group_category_9999", "group_category_abc", "course_section_9999", "course_section_abc")
        for pub in (False, True)
    ] + [
        Case("AG update missing section", f"{A}/{s['sec_ag']}", "teacher", "PUT", J,
             ag(**{"sub_context_codes][": "course_section_9999"}), True),
        Case("AG update missing section publish", f"{A}/{s['mc_ag']}", "teacher", "PUT", J,
             {**ag(**{"sub_context_codes][": "course_section_abc"}), "appointment_group[publish]": "1"}, True),
    ]

def dash(s):
    d = s["del_ev"]
    return [Case("dashboard several invitations", "/", "inv", headers=H),
            Case("dashboard sidebar Denver teacher", "/", "tzt", headers=H),
            Case("dashboard sidebar Denver student", "/", "tzs", headers=H),
            Case("course home sidebar Denver teacher", f"/courses/{s['c2']}", "tzt", headers=H),
            Case("course home sidebar Denver student", f"/courses/{s['c2']}", "tzs", headers=H),
            Case("course home UTC teacher (baseline)", f"/courses/{s['c2']}", "teacher", headers=H)] + [
        Case(f"deleted event {who} {path}", f"{path}/calendar_events/{d}{q}", who, headers=H)
        for path, whos in ((f"/courses/{s['c1']}", ("teacher", "s1", "outsider", None)), (f"/groups/{s['g1']}", ("s1", "outsider")),
                           (f"/accounts/{s['root']}", ("admin", "s1")), ("/courses/999999", ("teacher",)), ("/users/self", ("teacher",)))
        for who in whos for q in ("", "?calendar=1")
    ]

def inbox(s):
    P = f"/api/v1/conversations/{s['conv']}"
    return [Case(f"conversation update workflow_state [{ws}]", P, "teacher", "PUT", J, {"conversation[workflow_state]": ws}, True)
            for ws in ("foo", "", "deleted", "archived", "unread")] + [
        Case("Denver teacher starts conversation", "/api/v1/conversations", "tzt", "POST", J,
             {"recipients[]": str(s["tzs"]), "body": "from Denver", "subject": "tz"}, True),
        Case("Denver student replies", f"/api/v1/conversations/{s['tzconv']}/add_message", "tzs", "POST", J, {"body": "reply"}, True),
        Case("Denver teacher replies", f"/api/v1/conversations/{s['tzconv']}/add_message", "tzt", "POST", J, {"body": "again"}, True),
        Case("Denver teacher removes message", f"/api/v1/conversations/{s['tzconv']}/remove_messages", "tzt", "POST", J,
             {"remove[]": str(s["tzmsg"])}, True),
        Case("Denver student deletes conversation", f"/api/v1/conversations/{s['tzconv']}", "tzs", "DELETE", J, None, True),
    ]

SETS = {"k5": k5, "cal": cal, "inbox": inbox, "dash": dash}
