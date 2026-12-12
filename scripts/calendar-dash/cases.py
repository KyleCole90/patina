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


def appointment_errors(s):
    path = "/api/v1/appointment_groups"
    multi = f"{path}/{s['mc_ag']}"
    one = f"{path}/{s['one_ag']}"
    publish = {"appointment_group[publish]": "1"}
    contexts = "appointment_group[context_codes][]"
    times = "appointment_group[new_appointments][0][]"
    title = {"appointment_group[title]": "Changed"}
    out = [
        Case(f"republish {who}", multi, who, "PUT", J, {**title, **publish}, True)
        for who in ("teacher", "outsider", None)
    ] + [
        Case("republish only", one, "teacher", "PUT", J, publish, True),
        Case("publish pending", f"{path}/{s['pending']}", "teacher", "PUT", J, publish, True),
        Case("publish missing section", f"{path}/{s['pending']}", "teacher", "PUT", J,
             {**publish, "appointment_group[sub_context_codes][]": "course_section_999999"}, True),
        Case("broadcast missing section", f"{path}/{s['broken']}", "teacher", "PUT", J,
             {times: ["2027-02-05T10:00:00Z", "2027-02-05T11:00:00Z"]}, True),
        Case("delete missing section", f"{path}/{s['broken']}", "teacher", "DELETE", J, None, True),
    ]
    for code in (f"user_{s['s1']}", f"group_{s['g1']}", f"course_section_{s['sec1']}",
                 f"account_{s['root']}", "course_999999", "bogus"):
        form = {contexts: code, **title}
        out.append(Case(f"create {code}", path, "teacher", "POST", J, form, True))
        out.append(Case(f"update {code}", one, "teacher", "PUT", J, form, True))
    for start, end in [("invalid", "2027-02-01"), ("2027-02-01", "invalid"), ("invalid", "invalid")]:
        form = {times: [start, end]}
        out.append(Case(f"new slot {start} {end}", path, "teacher", "POST", J,
                        {contexts: f"course_{s['c1']}", **title, **form}, True))
        out.append(Case(f"add slot {start} {end}", one, "teacher", "PUT", J, form, True))
    for query in ("context_code=course_999999", "context_code[bad]=x", "context_code[][bad]=x",
                  f"context_code=course_{s['c1']}", "context_code=invalid"):
        out.append(Case(f"users {query}", f"{one}/users?{query}", "teacher", headers=J, write=True))
    return out


SETS["appointment_errors"] = appointment_errors


def inbox_edges(s):
    p = "/api/v1/conversations"
    one = f"{p}/{s['conv']}"
    out = [
        Case(f"private add recipients {who}", one + "/add_recipients", who, "POST", J,
             {"recipients[]": str(s["s2"])}, True) for who in ("teacher", "outsider", None)
    ] + [
        Case("private no recipients", one + "/add_recipients", "teacher", "POST", J, {}, True),
        Case("private existing recipient", one + "/add_recipients", "teacher", "POST", J,
             {"recipients[]": str(s["s1"])}, True),
        Case("uuid tag", f"{p}?filter[]=uuid:{s['uuid']}", "teacher", headers=J, write=True),
        Case("uuid and participant", f"{p}?filter[]=uuid:x&filter[]=user_{s['s1']}&filter_mode=and",
             "teacher", headers=J, write=True),
        Case("custom avatar", one + "?include[]=participant_avatars", "teacher", headers=J, write=True),
        Case("gravatar", one, "s1", headers=J, write=True),
        Case("recipient avatars", "/api/v1/search/recipients?search=Student", "teacher", headers=J, write=True),
        Case("temporary enrollment", f"/api/v1/search/recipients?context=course_{s['c1']}_students",
             "teacher", headers=J, write=True),
        Case("nested id", p, "teacher", "PUT", J,
             {"event": "star", "conversation_ids[][id]": str(s["conv"])}, True),
        Case("mixed ids", p, "teacher", "PUT", J, write=True,
             gql={"event": "star", "conversation_ids": [s["conv"], None, ["2"], True]}),
    ]
    for uid in (s["s1"], "self", "999999"):
        for headers in (X, H):
            out.append(Case(f"web recipient {uid} {headers['Accept']}",
                            f"/conversations/find_recipients?user_id={uid}", "teacher", headers=headers, write=True))
    for who in ("ta_sec2", "teacher", "admin", "s1", "outsider", None):
        out.append(Case(f"course recipients {who}", f"/api/v1/search/recipients?context=course_{s['c1']}",
                        who, headers=J, write=True))
    for name, tid in s["topics"].items():
        for who in ("teacher", "ta_sec2", "s1", "outsider", None):
            out.append(Case(f"discussion {name} {who}", f"/api/v1/search/recipients?context=discussion_topic_{tid}",
                            who, headers=J, write=True))
    for who in ("s1", "teacher"):
        out.append(Case(f"tag group {who}", p, who, "POST", J, {
            "recipients[]": f"differentiation_tag_{s['tag']}", "group_conversation": "true",
            "context_code": f"course_{s['c1']}", "body": "To the group"}, True))
    doc = """query GetTotalRecipients($userID: ID!, $context: String) {
      legacyNode(_id: $userID, type: User) {
        ... on User {
          id
          totalRecipients(context: $context)
        }
      }
    }"""
    for context in [f"course_{s['c1']}", f"group_{s['g1']}", f"section_{s['sec1']}",
                    f"discussion_topic_{s['topics']['section']}", f"differentiation_tag_{s['tag']}",
                    str(s["s1"]), f"{s['s1']},{s['s2']}", f"uuid:{s['uuid']}", f"uuid:{s['uuid']},{s['s1']}",
                    f"{s['s1'] + 10000000000000}", "bad", "course_99999", "group_99999",
                    "section_99999", "discussion_topic_99999"]:
        out.append(Case(f"total recipients {context}", "/api/graphql", "teacher", "POST", J,
                        write=True, gql={"query": doc, "operationName": "GetTotalRecipients",
                                         "variables": {"userID": str(s["teacher"]), "context": context}}))
    for name, cid in s["generated"].items():
        out.append(Case(f"generated message {name}", f"{p}/{cid}", "teacher", headers=J, write=True))
    return out


SETS["inbox_edges"] = inbox_edges


def feed_edges(s):
    return [
        Case(f"{key} {fmt} {who}", f"/feeds/calendars/{s[key]}.{fmt}", who,
             headers={"Accept": "*/*"}, write=True)
        for key in ("c1_feed", "teacher_feed", "s1_feed")
        for fmt in ("atom", "ics", "json", "html") for who in (None, "outsider")
    ]


def event_pages(s):
    course = f"/courses/{s['c1']}/calendar_events"
    cross = f"/courses/{s['c2']}/calendar_events"
    section = f"/course_sections/{s['sec1']}/calendar_events"
    out = []
    for path, event, who in [
        (course, "child_ev", "teacher"), (course, "parent_ev", "s1"),
        (course, "mc_slot1", "teacher"), (course, "mc_res_s1", "s1"),
        (course, "mc_res_s1", "outsider"), (course, "single", None),
        (cross, "single", "teacher"), (cross, "user_ev", "s1"),
        (f"/groups/{s['g1']}/calendar_events", "single", "s1"),
        (f"/users/{s['s1']}/calendar_events", "single", "s1"),
        (f"/accounts/{s['root']}/calendar_events", "single", "admin"),
        (course, "del_ev", "teacher"),
    ]:
        for suffix, headers in [("", H), ("", X), ("/edit", H)]:
            out.append(Case(f"{path} {event} {who} {suffix or headers['Accept']}",
                            f"{path}/{s[event]}{suffix}", who, headers=headers, write=True))
    for event in ("child_ev", "mc_slot1", "user_ev", "del_ev"):
        for who in ("s1", "outsider"):
            out.append(Case(f"section {event} {who}", f"{section}/{s[event]}", who, headers=H, write=True))
    for suffix in ("?calendar=1", "?return_to[]=calendar", "?return_to[bad]=calendar",
                   "?return_to=//elsewhere.example/calendar", "?return_to=calendar",
                   "/edit?return_to=%2Fcalendar%20with%20space", "/edit?return_to[]=calendar"):
        out.append(Case(f"calendar link {suffix}", f"{cross}/{s['single']}{suffix}",
                        "teacher", headers=H, write=True))
    return out


SETS.update(feed_edges=feed_edges, event_pages=event_pages)


def timetable_edges(s):
    path = f"/api/v1/courses/{s['c1']}/calendar_events/timetable"
    base = {"start_time": "14:00", "end_time": "15:00", "weekdays": "m"}
    out = []
    for label, fields in [
        ("defaults", {}), ("explicit start", {"course_start_at": "2027-01-11"}),
        ("bad start", {"course_start_at": "bad"}), ("blank start", {"course_start_at": ""}),
        ("number start", {"course_start_at": 13}), ("end string", {"course_end_at": "2027-01-18"}),
        ("end number", {"course_end_at": 15}), ("both", {"course_end_at": "2027-01-18", "course_start_at": "2027-01-01"}),
        ("repeat", {"weekdays": "m,m"}), ("false", {"course_start_at": False}),
        ("week list", {"weekdays": ["m"]}), ("number", {"start_time": 13}),
        ("array", {"end_time": ["3"]}), ("location", {"location_name": [3, "B"]}),
        ("trim", {"weekdays": "M, T,,"}), ("date as time", {"start_time": "2/Oct/2026"}),
    ]:
        out.append(Case(f"timetable {label}", path, "teacher", "POST", J, write=True,
                        gql={"timetables": {"all": [{**base, **fields}]}}))
    for who in ("teacher", "outsider", None):
        out.append(Case(f"timetable late error {who}", path, who, "POST", J, write=True,
                        gql={"timetables": {"all": [base], str(s["sec1"]): [{**base, "weekdays": "M,M"}]}}))
    return out


SETS["timetable_edges"] = timetable_edges


def inbox_options(s):
    p = "/api/v1/conversations"
    course = f"course_{s['c1']}"
    out = []
    for who, users, opts in [
        ("teacher", ["s1"], {}), ("teacher", ["s1", "s2"], {"group_conversation": "true"}),
        ("teacher", ["s2"], {"bulk_message": "true"}), ("s1", ["teacher"], {}),
        ("s2", ["teacher"], {}), ("outsider", ["s1"], {}), (None, ["s1"], {}),
    ]:
        out.append(Case(f"restricted create {who} {users} {opts}", p, who, "POST", J,
                        {"body": "test", "recipients[]": [str(s[u]) for u in users], "context_code": course, **opts}, True))
    for user in ("s1", "s2"):
        out.append(Case(f"auto response {user}", p, "teacher", "POST", J,
                        {"body": "test", "recipients[]": str(s[user])}, True))
    for ids in [[], ["s1"], ["s2"], ["s1", "s2"]]:
        out.append(Case(f"restricted reply {ids}", f"{p}/{s['course_conv']}/add_message", "teacher", "POST", J,
                        {"body": "reply", "recipients[]": [str(s[u]) for u in ids], "context_code": course}, True))
    return out


def inbox_delay(s):
    path = f"/api/v1/conversations/{s['conv']}/add_message"
    return [Case(f"delay {who} {data}", path, who, "POST", J, {"body": "reply", **data}, True)
            for who, data in [("teacher", {}), ("teacher", {"recipients[]": str(s["s1"])}),
                              ("teacher", {"context_code": f"course_{s['c1']}"}), ("outsider", {}), (None, {})]]


SETS.update(inbox_options=inbox_options, inbox_delay=inbox_delay)


def stream_edges(s):
    return [Case(f"stream {who}", "/dashboard/stream_items", who,
                 headers={**H, "X-Requested-With": "XMLHttpRequest"}, write=True)
            for who in ("s1", "s2", "teacher", "outsider", None)]


SETS["stream_edges"] = stream_edges


def planner_edges(s):
    import base64, json, urllib.parse
    path = "/api/v1/planner_notes"
    out = []
    for kind, obj in s["links"].items():
        typ = "assignment" if kind == "unpublished" else kind
        for who in ("teacher", "s1"):
            out.append(Case(f"linked {kind} {who}", path, who, "POST", J, {
                "todo_date": NOW, "linked_object_type": typ, "linked_object_id": obj, "course_id": s["c1"]}, True))
    data = {"todo_date": NOW, "title": "Custom", "linked_object_type": "assignment",
            "linked_object_id": s["links"]["assignment"], "course_id": s["c1"]}
    for who, diff in [("outsider", {}), (None, {}), ("s1", {"linked_object_type": "bad"}),
                      ("s1", {"linked_object_type": ""}), ("s1", {"linked_object_id": 999999}),
                      ("s1", {"course_id": s["c2"]}), ("s1", {"course_id": None})]:
        form = {k: v for k, v in {**data, **diff}.items() if v is not None}
        out.append(Case(f"linked {who} {diff}", path, who, "POST", J, form, True))
    path = f"/api/v1/planner/items?filter=all_ungraded_todo_items&context_codes[]=course_{s['c1']}&per_page=1"
    for who in ("teacher", "s1", "outsider", None):
        for order in ("asc", "desc"):
            out.append(Case(f"planner public {who} {order}", path + "&order=" + order, who, headers=J, write=True))
    leaf = ["2026-12-10 16:00:00.000000", s["links"]["wiki_page"]]
    for label, value in [("pages_0", leaf), ("discussions_0", leaf), ("other", leaf),
                         (1, leaf), ("pages_0", 2), ("pages_0", ["bad", 12]), ("pages_0", [3, 4]),
                         ("pages_0", [leaf[0], "1"]), ("pages_0", [None, leaf[1]])]:
        encoded = base64.urlsafe_b64encode(json.dumps([label, value], separators=(",", ":")).encode())
        out.append(Case(f"planner bookmark {label} {value}", path + "&page=bookmark:" +
                        urllib.parse.quote(encoded.rstrip(b"=")), "s1", headers=J, write=True))
    path = f"/api/v1/planner/items?filter=all_ungraded_todo_items&include[]=all_courses&observed_user_id={s['s1']}"
    for who in ("outsider", "teacher", "s1", None):
        out.append(Case(f"planner observed {who}", path, who, headers=J, write=True))
    return out


SETS["planner_edges"] = planner_edges


def event_writes(s):
    base = f"/courses/{s['c1']}/calendar_events"
    out = []
    for key in ("single", "parent_ev", "child_ev", "head", "mid", "mc_slot1", "mc_res_s1", "user_ev", "del_ev"):
        path = f"{base}/{s[key]}"
        for method in ("PUT", "DELETE"):
            data = {"calendar_event[title]": "New title", "calendar_event[description]": "More",
                    "calendar_event[start_at]": "2026-12-29 12:00"} if method == "PUT" else {}
            out.append(Case(f"web {method} {key}", path, "teacher", method, J, data, True))
    for who in ("s1", "outsider", None):
        for method in ("PUT", "DELETE"):
            path = f"{base}/{s['mc_res_s1']}"
            out.append(Case(f"web reservation {method} {who}", path, who, method, J,
                            {"calendar_event[comments]": "See you"}, True))
    child = {"context_code": f"course_section_{s['sec2']}", "start_at": "2026-12-12T15:00Z", "end_at": "2026-12-12T16:00Z"}
    for key in (None, "parent_ev"):
        method = "PUT" if key else "POST"
        path = f"{base}/{s[key]}" if key else base
        for name, fields in [
            ("child", {"child_event_data": [child]}),
            ("invalid", {"child_event_data": [child, child]}),
            ("remove", {"remove_child_events": True}),
            ("wrong context", {"context_code": f"course_{s['c2']}"}),
            ("time raises", {"child_event_data": [{**child, "start_at": "2026-99-99"}]}),
            ("series", {"rrule": "FREQ=DAILY;COUNT=4", "series_uuid": "2c0ddf83-e8c9-41a2-9d9d-a7d995dc0eb9"}),
            ("limit", {"participants_per_appointment": "4"}),
            ("long title", {"title": "A" * 300}),
        ]:
            out.append(Case(f"web {method} {name}", path, "teacher", method, J,
                            gql={"calendar_event": {"title": "Schedule", **fields}}, write=True))
        for name, fields in [("title", {"title": "A" * 300}), ("comments", {"comments": "C" * 300})]:
            out.append(Case(f"web {method} invalid html {name}", path, "teacher", method, H,
                            {f"calendar_event[{name}]": fields[name]}, True))
    out.append(Case("API invalid child time", E, "teacher", "POST", J, write=True, gql={"calendar_event": {
        "context_code": f"course_{s['c1']}", "title": "Schedule", "child_event_data": [{**child, "start_at": "2026-99-99"}]}}))
    return out


SETS["event_writes"] = event_writes


def inbox_avatars(s):
    return [c for c in inbox_edges(s) if "avatar" in c.name]


SETS["inbox_avatars"] = inbox_avatars


def assignment_moves(s):
    path = f"/api/v1/calendar_events/assignment_{s['links']['assignment']}"
    out = []
    for code in (None, f"course_{s['c1']}", f"course_{s['c2']}", "course_987654", "bad"):
        for who in ("teacher", "s1", "outsider", None):
            params = {"calendar_event[start_at]": "2026-12-12T12:00:00Z"}
            if code is not None:
                params["calendar_event[context_code]"] = code
            out.append(Case(f"move assignment {code} {who}", path, who, "PUT", J, params, True))
    return out


SETS["assignment_moves"] = assignment_moves


def observer_overrides(s):
    path = f"/api/v1/calendar_events?type=assignment&context_codes[]=course_{s['c1']}&all_events=true"
    return [Case(f"calendar overrides {who}", path, who, headers=J, write=True)
            for who in ("outsider", "obs", "s1", "s3", "teacher", "admin", None)]


SETS["observer_overrides"] = observer_overrides


def conference_sync(s):
    out = []
    for base in (f"/courses/{s['c1']}", "/api/v1"):
        path = f"{base}/calendar_events/{s['single']}"
        for who in ("teacher", "s1", "outsider", None):
            out.append(Case(f"sync {base} {who}", path, who, "PUT", J,
                            {"calendar_event[title]": "New meeting", "calendar_event[start_at]": "2026-12-11T13:00Z"}, True))
    return out


SETS["conference_sync"] = conference_sync


def upcoming_edges(s):
    return [Case(f"upcoming {who}", "/api/v1/users/self/upcoming_events", who, headers=J, write=True)
            for who in ("s1", "s2", "teacher", "obs", "outsider", None)]


SETS["upcoming_edges"] = upcoming_edges


def agent_dashboard(s):
    return [Case(f"learning agent {who}", "/", who, headers=H, write=True)
            for who in ("s1", "teacher", "obs", "outsider", None)]


SETS["agent_dashboard"] = agent_dashboard


def limited_dashboard(s):
    return [Case(f"limited {path} {who}", path, who, headers=H, write=True)
            for path in ("/", "/dashboard-sidebar")
            for who in ("s1", "teacher", "obs", "outsider", None)]


SETS["limited_dashboard"] = limited_dashboard


def widget_allowed(s):
    out = [Case(f"widget allowed {who}", "/", who, headers=H, write=True)
           for who in ("s1", "s2", "teacher", "obs", "outsider", None)]
    for who in ("obs", "s1", "teacher", "outsider", None):
        path = f"/dashboard-sidebar?observed_user_id={s['s2']}"
        out.append(Case(f"observing teacher {who}", path, who, headers=H, write=True))
    return out


SETS["widget_allowed"] = widget_allowed


def dashboard_edges(s):
    out = []
    for key in ["course_" + str(s["c1"]), "group_" + str(s["g1"]), "account_" + str(s["root"]),
                "user_" + str(s["s1"]), "course_section_" + str(s["sec1"]), "group_987654"]:
        for who in ("s1", "outsider"):
            out.append(Case(f"position {key} {who}", "/api/v1/users/self/dashboard_positions", who, "PUT", J,
                            {f"dashboard_positions[{key}]": "3"}, True))
    out.append(Case("position anonymous", "/api/v1/users/self/dashboard_positions", None, "PUT", J,
                    {f"dashboard_positions[group_{s['g1']}]": "3"}, True))
    for who in ("s1", "teacher", "outsider", None):
        out.append(Case(f"favorite leader {who}", "/api/v1/users/self/favorites/groups", who, headers=J, write=True))
        out.append(Case(f"dashboard query {who}", "/?tab=courses&source=home", who, headers=H, write=True))
    for who in ("teacher", "s1", "outsider", None):
        for query in ["", "asset_type=Submission&", "asset_type[]=DiscussionTopic&asset_type[]=Submission&"]:
            for user in (s["s1"], s["s2"]):
                path = f"/api/v1/users/self/activity_stream?{query}submission_user_id={user}"
                out.append(Case(f"stream {query} {user} {who}", path, who, headers=J, write=True))
    return out


SETS["dashboard_edges"] = dashboard_edges


def menu_invitations(s):
    return [Case(f"temporary invitation {path} {who}", path, who, headers=headers, write=True)
            for who in ("outsider", "teacher", None)
            for path, headers in [("/", H), ("/api/v1/dashboard/dashboard_cards", J)]]


SETS["menu_invitations"] = menu_invitations


def horizon_edges(s):
    return [Case(f"horizon {who} {query}", f"/api/v1/planner/items?context_codes[]=course_{s['c1']}{query}",
                 who, headers=J, write=True)
            for who in ("teacher", "s1", "outsider", None)
            for query in ("", "&filter=all_ungraded_todo_items")]


def anonymous_stream(s):
    return [Case(f"anonymous stream {who}", "/api/v1/users/self/activity_stream", who, headers=J, write=True)
            for who in ("teacher", "s1", "s2", "outsider", None)]


SETS.update(horizon_edges=horizon_edges, anonymous_stream=anonymous_stream)


def event_files(s):
    out = []
    for base in (E, f"/courses/{s['c1']}/calendar_events"):
        for who in ("teacher", "outsider", None):
            for label, sec in (("create", "sec1"), ("update", "sec1"), ("replace", "sec2")):
                creating = label == "create"
                path = base if creating else f"{base}/{s['parent_ev']}"
                fields = {"title": "Lecture", "context_code": f"course_{s['c1']}",
                          "description": f'<p><a href="/courses/{s["c1"]}/files/{s["doc"]}/download">Notes</a></p>',
                          "child_event_data": [{"context_code": f"course_section_{s[sec]}",
                                                "start_at": "2026-12-15T16:00Z", "end_at": "2026-12-15T17:00Z"}]}
                out.append(Case(f"{base} {label} {who}", path, who, "POST" if creating else "PUT", J,
                                write=True, gql={"calendar_event": fields}))
    return out


SETS["event_files"] = event_files


def include_contexts(s):
    codes = f"user_{s['s1']},account_{s['root']},course_syllabus_{s['c1']},group_{s['g1']}"
    bad = f"course_section_{s['sec1']},bad,account_99999,user_99999,course_bad"
    return [
        Case(f"calendar include {who} {items}", f"/calendar?include_contexts={items}", who, headers=H, write=True)
        for items in (codes, bad)
        for who in ("admin", "teacher", "s1", "outsider", None)
    ]


SETS["include_contexts"] = include_contexts


def event_changes(s):
    child = {"context_code": f"course_section_{s['sec2']}", "start_at": "2026-12-12T15:00Z", "end_at": "2026-12-12T16:00Z"}
    out = []
    for key, label, attrs in [
        ("head", "section", {"child_event_data": [child]}),
        ("mid", "invalid", {"child_event_data": [child, child]}),
        ("mid", "section", {"child_event_data": [child], "title": "Quiz"}),
        ("single", "move section", {"context_code": child["context_code"]}),
        ("single", "move appointment", {"context_code": f"appointment_group_{s['mc_ag']}"}),
        ("mc_slot1", "fields", {"title": "Change", "location_name": "Outside", "location_address": "1 Main St", "comments": "Bring notes"}),
        ("mc_slot1", "change time", {"start_at": "2027-02-12T15:00Z", "end_at": "2027-02-12T16:00Z"}),
        ("mc_slot1", "override", {"participants_per_appointment": 3, "important_dates": True, "description": "Another appointment"}),
        ("mc_slot2", "all day", {"all_day": True}),
        ("one_slot", "invalid", {"title": "a" * 300}),
        ("one_slot", "section", {"child_event_data": [child]}),
        ("one_slot", "move", {"context_code": f"course_{s['c1']}"}),
    ]:
        for who in ("teacher", "outsider", None):
            out.append(Case(f"update {key} {label} {who}", f"{E}/{s[key]}", who, "PUT", J, write=True,
                            gql={"calendar_event": attrs}))
    return out


SETS["event_changes"] = event_changes


def stale_stream(s):
    return [Case(f"stale stream {who}", "/api/v1/users/self/activity_stream", who, headers=J, write=True)
            for who in ("s1", "s2", "s3", "teacher", "outsider", None)]


SETS["stale_stream"] = stale_stream
