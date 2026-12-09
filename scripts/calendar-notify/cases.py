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

def _clean(f):
    return lambda s: [c for c in f(s) if c]

SETS = {"feed": _clean(feed), "web": web, "ag": ag, "pages": pages, "asgc": asgc}
