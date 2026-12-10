"""Case sets for rust/scripts/notify-c/diff.py (CASES_DIR=this dir)."""
from dataclasses import dataclass, field

NOW = "2026-12-09T12:00:00.000000Z"

@dataclass
class Case:
    name: str
    path: str
    who: str = None
    method: str = "GET"
    headers: dict = field(default_factory=dict)
    form: dict = None
    write: bool = False
    rows: object = None
    raw_body: object = None
    gql: dict = None

J = {"Accept": "application/json"}
E = "/api/v1/calendar_events"

def feed(s):
    ev = lambda **kw: {f"calendar_event[{k}]": v for k, v in kw.items()}
    return [
        Case("PUT series which=all moves start", f"{E}/{s['mid']}", "teacher", "PUT", J,
             {**ev(start_at="2026-12-21T10:15:00Z", title="moved"), "which": "all"}, True),
        Case("PUT series which=following moves start", f"{E}/{s['mid']}", "teacher", "PUT", J,
             {**ev(start_at="2026-12-21T10:15:00Z"), "which": "following"}, True),
        Case("PUT single moves start", f"{E}/{s['single']}", "teacher", "PUT", J, ev(start_at="2026-12-17T10:00:00Z", end_at="2026-12-17T11:00:00Z"), True),
        Case("PUT group event moves start (s1)", f"{E}/{s['gev']}", "s1", "PUT", J, ev(start_at="2026-12-15T12:00:00Z", end_at="2026-12-15T13:00:00Z"), True),
        Case("POST create in group (s1)", E, "s1", "POST", J,
             ev(context_code=f"group_{s['group']}", title="group new", start_at="2026-12-19T10:00:00Z"), True),
        Case("PUT single all_day", f"{E}/{s['single']}", "teacher", "PUT", J, ev(start_at="2026-12-17", all_day="true"), True),
        Case("PUT series which=following from head", f"{E}/{s['head']}", "teacher", "PUT", J,
             {**ev(start_at="2026-12-14T10:30:00Z"), "which": "following"}, True),
        Case("PUT single title only", f"{E}/{s['single']}", "teacher", "PUT", J, ev(title="renamed"), True),
        Case("PUT single by student", f"{E}/{s['single']}", "s1", "PUT", J, ev(start_at="2026-12-17T10:00:00Z"), True),
        Case("PUT single logged out", f"{E}/{s['single']}", None, "PUT", J, ev(start_at="2026-12-17T10:00:00Z"), True),
        Case("POST create in course", E, "teacher", "POST", J,
             ev(context_code=f"course_{s['course']}", title="new one", start_at="2026-12-18T10:00:00Z", end_at="2026-12-18T11:00:00Z"), True),
        Case("POST create by outsider", E, "outsider", "POST", J,
             ev(context_code=f"course_{s['course']}", title="nope", start_at="2026-12-18T10:00:00Z"), True),
        Case("POST s2 reserves slot2", f"{E}/{s['slot2']}/reservations", "s2", "POST", J, {}, True),
        Case("POST s1 reserves slot2 cancel existing", f"{E}/{s['slot2']}/reservations", "s1", "POST", J, {"cancel_existing": "true"}, True),
        Case("POST teacher reserves for s2", f"{E}/{s['slot2']}/reservations/{s['s2']}", "teacher", "POST", J, {}, True),
        Case("POST teacher reserves for s2 already reserved", f"{E}/{s['slot1']}/reservations/{s['s2']}", "teacher", "POST", J, {}, True),
        Case("POST s2 reserves slot2 cancel existing", f"{E}/{s['slot2']}/reservations", "s2", "POST", J, {"cancel_existing": "true"}, True),
        Case("DELETE s1 cancels reservation", f"{E}/{s['res']}", "s1", "DELETE", J, {"cancel_reason": "Too busy"}, True),
        Case("DELETE teacher deletes reservation", f"{E}/{s['res']}", "teacher", "DELETE", J, {"cancel_reason": "Closed"}, True),
        Case("DELETE single", f"{E}/{s['single']}", "teacher", "DELETE", J, {}, True),
        Case("PUT page notify_of_update", f"/api/v1/courses/{s['course']}/pages/{s['page']}", "teacher", "PUT", J,
             {"wiki_page[body]": "<p>v2</p>", "wiki_page[notify_of_update]": "true"}, True),
        Case("PUT page no notify", f"/api/v1/courses/{s['course']}/pages/{s['page']}", "teacher", "PUT", J,
             {"wiki_page[body]": "<p>v2</p>"}, True),
    ]

def web(s):
    C = f"/courses/{s['course']}/calendar_events"
    W = {"Accept": "application/json", "X-Canvas-Test-Forgery": "0"}
    ev = lambda **kw: {f"calendar_event[{k}]": v for k, v in kw.items()}
    html = '<p>See <a href="https://example.com/x">this</a> &amp; <strong>bring</strong> notes</p><script>alert(1)</script>'
    return [
        Case("web create html description", C, "teacher", "POST", W, ev(title="html", description=html, start_at="2026-12-18T10:00:00Z"), True),
        Case("web create plain description", C, "teacher", "POST", W, ev(title="plain", description="just text", start_at="2026-12-18T10:00:00Z"), True),
        Case("web create html by student", C, "s1", "POST", W, ev(title="no", description=html), True),
        Case("web update html description", f"{C}/{s['single']}", "teacher", "PUT", W, ev(description=html), True),
        Case("web update same title only", f"{C}/{s['single']}", "teacher", "PUT", W, ev(title="t2"), True),
        Case("show html description", f"{C}/{s['htmlev']}", "teacher"),
        Case("show html description student", f"{C}/{s['htmlev']}", "s1"),
        Case("show html description outsider", f"{C}/{s['htmlev']}", "outsider"),
        Case("show plain description", f"{C}/{s['single']}", "s1"),
    ]

def ag(s):
    A = "/api/v1/appointment_groups"
    return [
        Case("PUT ag new_appointments", f"{A}/{s['ag']}", "teacher", "PUT", J,
             {"appointment_group[new_appointments][0][]": ["2027-01-05T15:00:00Z", "2027-01-05T16:00:00Z"]}, True),
        Case("PUT ag title only", f"{A}/{s['ag']}", "teacher", "PUT", J, {"appointment_group[title]": "renamed"}, True),
        Case("PUT ag by student", f"{A}/{s['ag']}", "s1", "PUT", J,
             {"appointment_group[new_appointments][0][]": ["2027-01-05T15:00:00Z", "2027-01-05T16:00:00Z"]}, True),
        Case("PUT pending ag publish", f"{A}/{s['pending_ag']}", "teacher", "PUT", J, {"appointment_group[publish]": "1"}, True),
        Case("PUT pending ag publish with slots", f"{A}/{s['pending_ag']}", "teacher", "PUT", J,
             {"appointment_group[publish]": "1", "appointment_group[new_appointments][0][]": ["2027-01-06T15:00:00Z", "2027-01-06T16:00:00Z"]}, True),
        Case("PUT pending ag slots no publish", f"{A}/{s['pending_ag']}", "teacher", "PUT", J,
             {"appointment_group[new_appointments][0][]": ["2027-01-06T15:00:00Z", "2027-01-06T16:00:00Z"]}, True),
        Case("DELETE ag with reason", f"{A}/{s['ag']}?cancel_reason=snow", "teacher", "DELETE", J, None, True),
        Case("DELETE ag no reason", f"{A}/{s['ag']}", "teacher", "DELETE", J, None, True),
        Case("DELETE ag by student", f"{A}/{s['ag']}", "s1", "DELETE", J, None, True),
        Case("DELETE pending ag", f"{A}/{s['pending_ag']}", "teacher", "DELETE", J, None, True),
        Case("DELETE reservation by teacher", f"{E}/{s['res2']}?cancel_reason=sick", "teacher", "DELETE", J, None, True),
        Case("DELETE reservation by self", f"{E}/{s['res2']}", "s2", "DELETE", J, None, True),
        Case("DELETE reservation by self no observers", f"{E}/{s['res']}", "s1", "DELETE", J, None, True),
        Case("DELETE reservation logged out", f"{E}/{s['res']}", None, "DELETE", J, None, True),
    ]

def pages(s):
    H = {"Accept": "text/html"}
    return [
        Case("course calendar teacher", f"/courses/{s['course']}/calendar", "teacher", headers=H, write=True),
        Case("course calendar student", f"/courses/{s['course']}/calendar", "s1", headers=H, write=True),
        Case("course calendar outsider", f"/courses/{s['course']}/calendar", "outsider", headers=H, write=True),
        Case("course calendar include_contexts", f"/courses/{s['course']}/calendar?include_contexts=group_{s['group']}", "s1", headers=H, write=True),
        Case("course calendar missing", "/courses/999999/calendar", "teacher", headers=H),
        Case("course calendar logged out", f"/courses/{s['course']}/calendar", None, headers=H),
        Case("group calendar member", f"/groups/{s['group']}/calendar", "s1", headers=H, write=True),
        Case("group calendar teacher", f"/groups/{s['group']}/calendar", "teacher", headers=H, write=True),
        Case("group calendar outsider", f"/groups/{s['group']}/calendar", "outsider", headers=H, write=True),
        Case("user calendar teacher", "/calendar", "teacher", headers=H, write=True),
    ]

def asgc(s):
    f = lambda **kw: {f"assignment[{k}]": v for k, v in kw.items()}
    out = []
    for k in ["restricted", "unrestricted", "term_ended", "open"]:
        C = f"/api/v1/courses/{s['c_' + k]}/assignments"
        out += [
            Case(f"create published {k}", C, "teacher", "POST", J, f(name="Lab", published="true", due_at="2026-12-15T17:00:00Z"), True),
            Case(f"update due date {k}", f"{C}/{s['a_' + k]}", "teacher", "PUT", J, f(due_at="2026-12-22T15:30:00Z"), True),
            Case(f"notify_of_update {k}", f"{C}/{s['a_' + k]}", "teacher", "PUT", J, f(notify_of_update="true", points_possible="6"), True),
        ]
    return out

def w21_cal(s):
    A = "/api/v1/appointment_groups"
    ev = lambda **kw: {f"calendar_event[{k}]": v for k, v in kw.items()}
    return [
        # 1. Multi-course AG
        Case("POST multi-course AG publish", A, "teacher", "POST", J, {
            "appointment_group[title]": "Dual Hours",
            "appointment_group[context_codes][]": [f"course_{s['c1']}", f"course_{s['c2']}"],
            "appointment_group[participants_per_appointment]": "2",
            "appointment_group[publish]": "1",
            "appointment_group[new_appointments][0][]": ["2027-01-20T12:00:00Z", "2027-01-20T13:00:00Z"],
        }, True),
        Case("PUT multi-course AG add slots", f"{A}/{s['mc_ag']}", "teacher", "PUT", J, {
            "appointment_group[new_appointments][0][]": ["2027-01-10T15:00:00Z", "2027-01-10T16:00:00Z"],
        }, True),
        Case("DELETE multi-course AG", f"{A}/{s['mc_ag']}?cancel_reason=holiday", "teacher", "DELETE", J, None, True),
        Case("POST s2 reserves multi-course slot2", f"{E}/{s['mc_slot2']}/reservations", "s2", "POST", J, {}, True),
        Case("POST teacher reserves multi-course slot2 for s1", f"{E}/{s['mc_slot2']}/reservations/{s['s1']}", "teacher", "POST", J, {}, True),
        Case("DELETE s2 cancels multi-course res", f"{E}/{s['mc_res_s2']}?cancel_reason=busy", "s2", "DELETE", J, None, True),
        Case("DELETE teacher deletes multi-course s1 res", f"{E}/{s['mc_res_s1']}?cancel_reason=moved", "teacher", "DELETE", J, None, True),
        # 2. Section sub-context AG
        Case("POST section AG publish", A, "teacher", "POST", J, {
            "appointment_group[title]": "Sec A Only",
            "appointment_group[context_codes][]": [f"course_{s['c1']}"],
            "appointment_group[sub_context_codes][]": [f"course_section_{s['sec1']}"],
            "appointment_group[participants_per_appointment]": "2",
            "appointment_group[publish]": "1",
            "appointment_group[new_appointments][0][]": ["2027-01-21T12:00:00Z", "2027-01-21T13:00:00Z"],
        }, True),
        Case("POST s1 reserves sec AG slot2", f"{E}/{s['sec_slot2']}/reservations", "s1", "POST", J, {}, True),
        Case("DELETE s1 cancels sec AG res", f"{E}/{s['sec_res_s1']}?cancel_reason=ill", "s1", "DELETE", J, None, True),
        Case("DELETE sec AG", f"{A}/{s['sec_ag']}?cancel_reason=done", "teacher", "DELETE", J, None, True),
        # 3. Group-signup AG
        Case("POST group AG publish", A, "teacher", "POST", J, {
            "appointment_group[title]": "Team Reviews",
            "appointment_group[context_codes][]": [f"course_{s['c1']}"],
            "appointment_group[sub_context_codes][]": [f"group_category_{s['gc']}"],
            "appointment_group[participants_per_appointment]": "2",
            "appointment_group[publish]": "1",
            "appointment_group[new_appointments][0][]": ["2027-01-22T12:00:00Z", "2027-01-22T13:00:00Z"],
        }, True),
        Case("PUT group AG add slots", f"{A}/{s['grp_ag']}", "teacher", "PUT", J, {
            "appointment_group[new_appointments][0][]": ["2027-01-12T15:00:00Z", "2027-01-12T16:00:00Z"],
        }, True),
        Case("POST s1 reserves group AG slot2", f"{E}/{s['grp_slot2']}/reservations", "s1", "POST", J, {}, True),
        Case("POST teacher reserves group AG slot2 for g2", f"{E}/{s['grp_slot2']}/reservations/{s['g2']}", "teacher", "POST", J, {}, True),
        Case("POST teacher moves g1 reservation cancel_existing", f"{E}/{s['grp_slot2']}/reservations/{s['g1']}", "teacher", "POST", J, {"cancel_existing": "true"}, True),
        Case("DELETE s1 cancels group AG res", f"{E}/{s['grp_res']}?cancel_reason=resched", "s1", "DELETE", J, None, True),
        Case("DELETE teacher deletes group AG res", f"{E}/{s['grp_res']}?cancel_reason=closed", "teacher", "DELETE", J, None, True),
        Case("DELETE group AG", f"{A}/{s['grp_ag']}?cancel_reason=canceled", "teacher", "DELETE", J, None, True),
        # 4. Slot delete (cascading reservations + last slot cascading AG delete)
        Case("DELETE multi-course slot1 with reservations", f"{E}/{s['mc_slot1']}?cancel_reason=rain", "teacher", "DELETE", J, None, True),
        Case("DELETE last slot cascades to AG delete", f"{E}/{s['one_slot']}?cancel_reason=last", "teacher", "DELETE", J, None, True),
        # 5. Series create, child_event_data create/update, update_from_series rrule, user event by admin
        Case("POST rrule series create", E, "teacher", "POST", J, ev(
            context_code=f"course_{s['c1']}", title="Standup",
            start_at="2026-12-20T10:00:00Z", end_at="2026-12-20T10:30:00Z",
            rrule="FREQ=DAILY;INTERVAL=1;COUNT=3",
        ), True),
        Case("POST child_event_data create", E, "teacher", "POST", J, {
            **ev(context_code=f"course_{s['c1']}", title="Split Lab"),
            "calendar_event[child_event_data][0][context_code]": f"course_section_{s['sec1']}",
            "calendar_event[child_event_data][0][start_at]": "2026-12-22T10:00:00Z",
            "calendar_event[child_event_data][0][end_at]": "2026-12-22T11:00:00Z",
            "calendar_event[child_event_data][1][context_code]": f"course_section_{s['sec2']}",
            "calendar_event[child_event_data][1][start_at]": "2026-12-23T10:00:00Z",
            "calendar_event[child_event_data][1][end_at]": "2026-12-23T11:00:00Z",
        }, True),
        Case("PUT single to series rrule", f"{E}/{s['single']}", "teacher", "PUT", J, ev(
            start_at="2026-12-16T11:00:00Z", end_at="2026-12-16T12:00:00Z",
            rrule="FREQ=DAILY;INTERVAL=1;COUNT=2",
        ), True),
        Case("PUT series which=all new rrule", f"{E}/{s['head']}", "teacher", "PUT", J, {
            **ev(start_at="2026-12-14T11:00:00Z", end_at="2026-12-14T12:00:00Z", rrule="FREQ=WEEKLY;INTERVAL=1;COUNT=2"),
            "which": "all",
        }, True),
        Case("PUT series which=following new rrule", f"{E}/{s['mid']}", "teacher", "PUT", J, {
            **ev(start_at="2026-12-21T11:00:00Z", end_at="2026-12-21T12:00:00Z", rrule="FREQ=DAILY;INTERVAL=1;COUNT=2"),
            "which": "following",
        }, True),
        Case("PUT series to single blank rrule", f"{E}/{s['head']}", "teacher", "PUT", J, {
            **ev(start_at="2026-12-14T12:00:00Z", end_at="2026-12-14T13:00:00Z", rrule=""),
            "which": "all",
        }, True),
        Case("PUT child_event_data update and add", f"{E}/{s['parent_ev']}", "teacher", "PUT", J, {
            "calendar_event[child_event_data][0][context_code]": f"course_section_{s['sec1']}",
            "calendar_event[child_event_data][0][start_at]": "2026-12-18T12:00:00Z",
            "calendar_event[child_event_data][0][end_at]": "2026-12-18T13:00:00Z",
            "calendar_event[child_event_data][1][context_code]": f"course_section_{s['sec2']}",
            "calendar_event[child_event_data][1][start_at]": "2026-12-19T12:00:00Z",
            "calendar_event[child_event_data][1][end_at]": "2026-12-19T13:00:00Z",
        }, True),
        Case("POST user event by admin", E, "admin", "POST", J, ev(
            context_code=f"user_{s['s1']}", title="Advisor Meeting",
            start_at="2026-12-24T10:00:00Z", end_at="2026-12-24T11:00:00Z",
        ), True),
        Case("PUT user event by admin", f"{E}/{s['user_ev']}", "admin", "PUT", J, ev(
            start_at="2026-12-20T12:00:00Z", end_at="2026-12-20T13:00:00Z",
        ), True),
        # 6. Unauthorized and logged-out checks
        Case("DELETE slot unauthorized outsider", f"{E}/{s['mc_slot1']}", "outsider", "DELETE", J, None, True),
        Case("DELETE slot logged out", f"{E}/{s['mc_slot1']}", None, "DELETE", J, None, True),
        Case("POST group AG unauthorized s1", A, "s1", "POST", J, {
            "appointment_group[title]": "Nope",
            "appointment_group[context_codes][]": [f"course_{s['c1']}"],
            "appointment_group[sub_context_codes][]": [f"group_category_{s['gc']}"],
            "appointment_group[publish]": "1",
        }, True),
    ]

def w21_locale_notif(s):
    asg = lambda **kw: {f"assignment[{k}]": v for k, v in kw.items()}
    return [
        # Locale assignment emails (course locale, sub-account default_locale, user locale, summaries, dashboard)
        Case("POST es course asg created with due", f"/api/v1/courses/{s['c_es']}/assignments", "teacher", "POST", J,
             asg(name="Nuevo Lab", published="true", due_at="2026-12-25T17:00:00Z"), True),
        Case("POST es course asg created no due", f"/api/v1/courses/{s['c_es']}/assignments", "teacher", "POST", J,
             asg(name="Sin Fecha", published="true"), True),
        Case("PUT es course asg due changed", f"/api/v1/courses/{s['c_es']}/assignments/{s['a_es']}", "teacher", "PUT", J,
             asg(due_at="2026-12-28T15:30:00Z"), True),
        Case("PUT es course asg notify_of_update", f"/api/v1/courses/{s['c_es']}/assignments/{s['a_es']}", "teacher", "PUT", J,
             asg(notify_of_update="true", points_possible="12"), True),
        Case("POST fr sub-account asg created", f"/api/v1/courses/{s['c_fr']}/assignments", "teacher", "POST", J,
             asg(name="Nouveau TP", published="true", due_at="2026-12-25T17:00:00Z"), True),
        Case("PUT fr sub-account asg due changed", f"/api/v1/courses/{s['c_fr']}/assignments/{s['a_fr']}", "teacher", "PUT", J,
             asg(due_at="2026-12-28T15:30:00Z"), True),
        Case("PUT fr sub-account asg notify_of_update", f"/api/v1/courses/{s['c_fr']}/assignments/{s['a_fr']}", "teacher", "PUT", J,
             asg(notify_of_update="true", points_possible="15"), True),
        Case("POST mix user-locale asg created", f"/api/v1/courses/{s['c_mix']}/assignments", "teacher", "POST", J,
             asg(name="Mixed Lab", published="true", due_at="2026-12-26T17:00:00Z"), True),
        Case("PUT mix user-locale asg due changed", f"/api/v1/courses/{s['c_mix']}/assignments/{s['a_mix']}", "teacher", "PUT", J,
             asg(due_at="2026-12-29T15:30:00Z"), True),
        # Announcements: observers, created-by-you, section-specific, comments disabled, markup
        Case("POST ann with observers & created-by-you", f"/api/v1/courses/{s['c_mix']}/discussion_topics", "teacher", "POST", J,
             {"title": "Big News", "message": "<p>Hello <strong>world</strong> &amp; friends</p>", "is_announcement": "true", "published": "true"}, True),
        Case("POST ann section-specific", f"/api/v1/courses/{s['c_mix']}/discussion_topics", "teacher", "POST", J,
             {"title": "Sec One News", "message": "<p>Only sec one</p>", "is_announcement": "true", "published": "true",
              "specific_sections": str(s["sec1"])}, True),
        Case("POST ann lock_all_announcements", f"/api/v1/courses/{s['c_locked']}/discussion_topics", "teacher", "POST", J,
             {"title": "Locked News", "message": "<p>No replies</p>", "is_announcement": "true", "published": "true"}, True),
        Case("POST ann plain text message", f"/api/v1/courses/{s['c_mix']}/discussion_topics", "teacher", "POST", J,
             {"title": "Plain News", "message": "Just plain text", "is_announcement": "true", "published": "true"}, True),
        # Discussion entries: long author name, author email, anonymous, graded
        Case("POST entry long author name", f"/api/v1/courses/{s['c_mix']}/discussion_topics/{s['t_plain']}/entries", "long_author", "POST", J,
             {"message": "<p>Long name reply</p>"}, True),
        Case("POST entry author_email_in_notifications", f"/api/v1/courses/{s['c_email']}/discussion_topics/{s['t_email']}/entries", "teacher", "POST", J,
             {"message": "<p>With email</p>"}, True),
        Case("POST entry anonymous topic student", f"/api/v1/courses/{s['c_mix']}/discussion_topics/{s['t_anon']}/entries", "s_es", "POST", J,
             {"message": "<p>Secret reply</p>"}, True),
        Case("POST entry graded topic", f"/api/v1/courses/{s['c_mix']}/discussion_topics/{s['t_graded']}/entries", "teacher", "POST", J,
             {"message": "<p>Graded reply</p>"}, True),
        # Unauthorized check
        Case("POST es asg unauthorized outsider", f"/api/v1/courses/{s['c_es']}/assignments", "outsider", "POST", J,
             asg(name="Nope", published="true"), True),
    ]

def w21_broadcasts(s):
    C = f"/api/v1/courses/{s['course']}"
    return [
        # Wiki pages notify_of_update
        Case("PUT wiki page title change notify", f"{C}/pages/{s['p_course']}", "teacher", "PUT", J,
             {"wiki_page[title]": "New Syllabus", "wiki_page[body]": "<p>v2</p>", "wiki_page[notify_of_update]": "true"}, True),
        Case("PUT wiki page locked notify", f"{C}/pages/{s['p_locked']}", "teacher", "PUT", J,
             {"wiki_page[body]": "<p>secret v2</p>", "wiki_page[notify_of_update]": "true"}, True),
        Case("PUT wiki page group notify", f"/api/v1/groups/{s['group']}/pages/{s['p_group']}", "s1", "PUT", J,
             {"wiki_page[body]": "<p>g2</p>", "wiki_page[notify_of_update]": "true"}, True),
        Case("PUT wiki page concluded course notify", f"/api/v1/courses/{s['concluded']}/pages/{s['p_concluded']}", "teacher", "PUT", J,
             {"wiki_page[body]": "<p>old v2</p>", "wiki_page[notify_of_update]": "true"}, True),
        Case("PUT wiki page in module notify", f"{C}/pages/{s['p_mod']}", "teacher", "PUT", J,
             {"wiki_page[body]": "<p>m2</p>", "wiki_page[notify_of_update]": "true"}, True),
        # Quizzes notify_of_update & due_at change
        Case("PUT quiz api notify_of_update", f"{C}/quizzes/{s['quiz']}", "teacher", "PUT", J,
             {"quiz[description]": "<p>updated</p>", "quiz[notify_of_update]": "true"}, True),
        Case("PUT quiz classic notify_of_update", f"/courses/{s['course']}/quizzes/{s['quiz']}", "teacher", "PUT",
             {"Accept": "application/json", "X-Canvas-Test-Forgery": "0"},
             {"quiz[description]": "<p>updated</p>", "quiz[notify_of_update]": "1"}, True),
        Case("PUT quiz classic due_at change", f"/courses/{s['course']}/quizzes/{s['quiz']}", "teacher", "PUT",
             {"Accept": "application/json", "X-Canvas-Test-Forgery": "0"},
             {"quiz[due_at]": "2026-12-27T17:00:00Z"}, True),
        # Assignment overrides
        Case("POST override create due_at", f"{C}/assignments/{s['asg']}/overrides", "teacher", "POST", J,
             {"assignment_override[student_ids][]": [str(s["s2"])], "assignment_override[due_at]": "2026-12-24T17:00:00Z"}, True),
        Case("PUT override update due_at", f"{C}/assignments/{s['asg']}/overrides/{s['ov']}", "teacher", "PUT", J,
             {"assignment_override[due_at]": "2026-12-26T17:00:00Z"}, True),
        # Peer reviews
        Case("POST peer review create", f"{C}/assignments/{s['asg']}/submissions/{s['s1']}/peer_reviews", "teacher", "POST", J,
             {"user_id": str(s["s2"])}, True),
        # GraphQL discussion mention
        Case("GQL CreateDiscussionEntry mention", "/api/graphql", "teacher", "POST", J, None, True, gql={
            "query": """mutation($topicId: ID!, $message: String!) {
              createDiscussionEntry(input: {discussionTopicId: $topicId, message: $message}) {
                discussionEntry { _id }
                errors { attribute message }
              }
            }""",
            "variables": {
                "topicId": str(s["topic"]),
                "message": f'<p>Hey <span class="mention" data-mention-id="{s["s1"]}">Student One</span> check this</p>',
            },
        }),
        # Groups
        Case("POST group create with invitees", f"/api/v1/group_categories/{s['gc']}/groups", "teacher", "POST", J,
             {"name": "Team Beta", "invitees[]": [str(s["s2"])]}, True),
        Case("POST group invite", f"/api/v1/groups/{s['group']}/invite", "teacher", "POST", J,
             {"invitees[]": ["student.two@example.com"]}, True),
        # Enrollments
        Case("POST enroll active notify=true", f"{C}/enrollments", "teacher", "POST", J,
             {"enrollment[user_id]": str(s["s3"]), "enrollment[type]": "StudentEnrollment",
              "enrollment[enrollment_state]": "active", "enrollment[notify]": "true"}, True),
        Case("POST enroll invited notify=true", f"{C}/enrollments", "teacher", "POST", J,
             {"enrollment[user_id]": str(s["s3"]), "enrollment[type]": "StudentEnrollment",
              "enrollment[enrollment_state]": "invited", "enrollment[notify]": "true"}, True),
        Case("POST enroll prereg invited notify=true", f"{C}/enrollments", "teacher", "POST", J,
             {"enrollment[user_id]": str(s["prereg"]), "enrollment[type]": "StudentEnrollment",
              "enrollment[enrollment_state]": "invited", "enrollment[notify]": "true"}, True),
        Case("POST accept course invitation", f"/courses/{s['course']}/accept_invitation", "s3", "POST",
             {"Accept": "application/json", "X-Canvas-Test-Forgery": "0"}, {}, True),
    ]

def _clean(f):
    return lambda s: [c for c in f(s) if c]

SETS = {"feed": _clean(feed), "web": web, "ag": ag, "pages": pages, "asgc": asgc,
        "w21_cal": w21_cal, "w21_locale_notif": w21_locale_notif, "w21_broadcasts": w21_broadcasts}
