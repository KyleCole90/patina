"""Case sets for diff.py. `who` names a seed pseudonym (`<who>_p`), None is logged out."""
import urllib.parse
from dataclasses import dataclass, field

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

JSON_H = {"Accept": "application/json"}

TIMES = ["", "2026-03-08 02:30", "2026-03-08 01:30", "2026-11-01 01:30", "2026-03-01", "2026-03-08T07:00:00Z",
         "Mar 8 2026 2am", "garbage", "2026-13-45", "x" * 130]

def cc(s):
    out = []
    who_root = [("admin", s["root"]), ("tzadmin", s["root"]), ("nyadmin", s["root2"])]
    for who, root in who_root:
        h = {**JSON_H, "X-Canvas-Test-Domain-Root-Account": str(root)}
        hc = {"Accept": "text/csv", "X-Canvas-Test-Domain-Root-Account": str(root)}
        base = f"/api/v1/accounts/{root}"
        out.append(Case(f"bounced json {who}", f"{base}/bounced_communication_channels", who, "GET", h))
        out.append(Case(f"bounced csv {who}", f"{base}/bounced_communication_channels.csv", who, "GET", hc))
        out.append(Case(f"unconfirmed csv {who}", f"{base}/unconfirmed_communication_channels.csv", who, "GET", hc))
        for t in TIMES:
            q = urllib.parse.urlencode({"after": t})
            q2 = urllib.parse.urlencode({"before": t})
            out.append(Case(f"bounced after={t[:20]!r} {who}", f"{base}/bounced_communication_channels?{q}", who, "GET", h))
            out.append(Case(f"unconfirmed before={t[:20]!r} {who}", f"{base}/unconfirmed_communication_channels?{q2}", who, "GET", h))
        out.append(Case(f"bulk_confirm before {who}", f"{base}/unconfirmed_communication_channels/confirm", who, "POST", h,
                        {"before": "2026-03-08 02:30"}, True))
        out.append(Case(f"bulk_confirm bad {who}", f"{base}/unconfirmed_communication_channels/confirm", who, "POST", h,
                        {"after": "2026-13-45"}, True))
    h = {**JSON_H, "X-Canvas-Test-Domain-Root-Account": str(s["root"])}
    base = f"/api/v1/accounts/{s['root']}"
    out.append(Case("bounced after outsider", f"{base}/bounced_communication_channels?after=2026-03-01", "outsider", "GET", h))
    out.append(Case("bounced after logged out", f"{base}/bounced_communication_channels?after=2026-03-01", None, "GET", h))
    out.append(Case("bulk_confirm outsider", f"{base}/unconfirmed_communication_channels/confirm", "outsider", "POST", h,
                    {"before": "2026-03-08 02:30"}, True))
    out.append(Case("bulk_confirm logged out", f"{base}/unconfirmed_communication_channels/confirm", None, "POST", h,
                    {"before": "2026-03-08 02:30"}, True))
    return out

def tt_form(key, rows):
    form = []
    for r in rows:
        for k, v in r.items():
            form.append((f"timetables[{key}][][{k}]", v))
    return form

TT_TIMES = [("2:00 pm", "3:15 pm"), ("14:30", "15:20"), ("2pm", "3pm"), ("02:30", "03:30"), ("1:30", "2:45"),
            ("10:00 EST", "11:00 EST"), ("12am", "1am"), ("garbage", "3pm"), ("2pm", "25:00"), ("", "3pm"),
            ("2026-01-01 9:00", "10:00"), ("9:00:30.5", "10:00")]

def tt(s):
    out = []
    for who, course, root in [("tutc", "c_ny", "root"), ("tden", "c_ny", "root"), ("tak", "c_utc", "root"),
                              ("tden", "c_utc", "root"), ("t2", "c_den", "root2")]:
        h = {**JSON_H, "X-Canvas-Test-Domain-Root-Account": str(s[root])}
        path = f"/api/v1/courses/{s[course]}/calendar_events/timetable"
        for st, et in TT_TIMES:
            form = tt_form("all", [{"weekdays": "Sun,Tue,Th", "start_time": st, "end_time": et, "location_name": "Room"}])
            out.append(Case(f"timetable {st!r}-{et!r} {who} {course}", path, who, "POST", h, form, True))
        if course == "c_ny":
            form = tt_form(str(s["sec"]), [{"weekdays": "M,W,F", "start_time": "1:30 am", "end_time": "2:30 am"}])
            out.append(Case(f"timetable section {who}", path, who, "POST", h, form, True))
    h = {**JSON_H, "X-Canvas-Test-Domain-Root-Account": str(s["root"])}
    path = f"/api/v1/courses/{s['c_ny']}/calendar_events/timetable"
    form = tt_form("all", [{"weekdays": "Tue", "start_time": "2pm", "end_time": "3pm"}])
    out.append(Case("timetable student", path, "stu", "POST", h, form, True))
    out.append(Case("timetable logged out", path, None, "POST", h, form, True))
    return out

def feeds(s):
    out = []
    for tag, root in [("r1", "root"), ("r2", "root2")]:
        h = {"X-Canvas-Test-Domain-Root-Account": str(s[root])}
        paths = [
            ("announcements", f"/feeds/announcements/enrollment_{s[tag + '_enr']}.atom"),
            ("groups membership", f"/feeds/groups/group_membership_{s[tag + '_gm']}.atom"),
            ("groups group", f"/feeds/groups/group_{s[tag + '_group']}.atom"),
            ("conversations", f"/feeds/conversations/user_{s[tag + '_teacher_uuid']}.atom"),
            ("forums", f"/feeds/forums/enrollment_{s[tag + '_enr']}.atom"),
            ("topic entries", f"/feeds/topics/{s[tag + '_topic']}/enrollment_{s[tag + '_enr']}.atom"),
            ("courses", f"/feeds/courses/enrollment_{s[tag + '_enr']}.atom"),
            ("users", f"/feeds/users/user_{s[tag + '_student_uuid']}.atom"),
        ]
        for who in [None, tag + "_s", tag + "_tz"]:
            for name, path in paths:
                out.append(Case(f"{name} {tag} {who}", path, who, "GET", h))
    return out

ASG_DUE = ["2026-03-08T02:30:00", "2026-11-01T01:30:00", "2026-03-01T00:00:00", "2026-03-01T23:59:00",
           "2026-03-08T07:00:00Z", "2026-03-08T07:00:00+05:30", "2026-03-08T07:00:00.123456789",
           "2026-03-01", "2026-02-31T10:00:00", "garbage", ""]

def asg(s):
    out = []
    for who, course, root in [("tutc", "c_ny", "root"), ("tden", "c_utc", "root"), ("tak", "c_ny", "root"),
                              ("t2", "c_den", "root2")]:
        h = {**JSON_H, "X-Canvas-Test-Domain-Root-Account": str(s[root])}
        base = f"/api/v1/courses/{s[course]}/assignments"
        for due in ASG_DUE:
            form = {"assignment[name]": "New", "assignment[due_at]": due, "assignment[points_possible]": "3"}
            out.append(Case(f"create due={due!r} {who} {course}", base, who, "POST", h, form, True))
            out.append(Case(f"update a1 due={due!r} {who} {course}", f"{base}/{s[course + '_a1']}", who, "PUT", h,
                            {"assignment[due_at]": due}, True))
        form = {"assignment[lock_at]": "2026-03-20T00:00:00", "assignment[unlock_at]": "2026-02-01T00:00:00"}
        out.append(Case(f"update a1 lock/unlock {who} {course}", f"{base}/{s[course + '_a1']}", who, "PUT", h, form, True))
        out.append(Case(f"update a2 name {who} {course}", f"{base}/{s[course + '_a2']}", who, "PUT", h,
                        {"assignment[name]": "Renamed"}, True))
        out.append(Case(f"update a1 same name {who} {course}", f"{base}/{s[course + '_a1']}", who, "PUT", h,
                        {"assignment[name]": "A1"}, True))
        out.append(Case(f"update a2 same due {who} {course}", f"{base}/{s[course + '_a2']}", who, "PUT", h,
                        {"assignment[due_at]": "2026-03-10T10:59:00Z"}, True))
    h = {**JSON_H, "X-Canvas-Test-Domain-Root-Account": str(s["root"])}
    base = f"/api/v1/courses/{s['c_ny']}/assignments"
    for who in ["stu", None]:
        out.append(Case(f"create {who}", base, who, "POST", h, {"assignment[name]": "X", "assignment[due_at]": "2026-03-01T00:00:00"}, True))
        out.append(Case(f"update {who}", f"{base}/{s['c_ny_a1']}", who, "PUT", h, {"assignment[due_at]": "2026-03-01T00:00:00"}, True))
    return out

SETS = {"cc": cc, "tt": tt, "feeds": feeds, "asg": asg}

# --- wave 17 (timeparse-b): seed_w17.rb ---------------------------------
import json as _json, os as _os, re as _re

def _gql_doc():
    src = open(_os.path.join(_os.path.dirname(_os.path.abspath(__file__)), "../../crates/web/src/routes/graphql/ops_wave10.rs")).read()
    return _re.search(r'const DOC_CREATE_TOPIC_PLAIN: &str = r#"(.*?)"#;', src, _re.S).group(1)

OV_TIMES = ["2026-03-08T02:30:00", "2026-03-01T00:00:00", "2026-03-01", "2026-03-08T07:00:00Z",
            "Mar 8 2026 2am", "2026-03-01 00:00", "garbage", ""]
WHO = [("tutc", "c_utc", "root"), ("tutc", "c_ny", "root"), ("tden", "c_utc", "root"), ("tak", "c_ny", "root"), ("t2", "c_den", "root2")]

def w17(s):
    out = []
    for who, course, root in WHO:
        h = {**JSON_H, "X-Canvas-Test-Domain-Root-Account": str(s[root])}
        c, a1, a2 = s[course], s[course + "_a1"], s[course + "_a2"]
        ovs = f"/api/v1/courses/{c}/assignments/{a1}/overrides"
        for t in OV_TIMES:
            out.append(Case(f"ov create due={t!r} {who} {course}", ovs, who, "POST", h,
                            {"assignment_override[course_section_id]": str(s[course + "_dsec"]),
                             "assignment_override[due_at]": t, "assignment_override[lock_at]": t}, True))
            out.append(Case(f"ov update due={t!r} {who} {course}", f"{ovs}/{s[course + '_ov']}", who, "PUT", h,
                            {"assignment_override[due_at]": t, "assignment_override[unlock_at]": t}, True))
            out.append(Case(f"ov batch due={t!r} {who} {course}", f"/api/v1/courses/{c}/assignments/overrides", who, "PUT", h,
                            {"assignment_overrides[][id]": str(s[course + "_ov"]), "assignment_overrides[][assignment_id]": str(a1),
                             "assignment_overrides[][due_at]": t}, True))
            out.append(Case(f"lod asg due={t!r} {who} {course}", f"/api/v1/courses/{c}/assignments/{a2}/date_details", who, "PUT", h,
                            {"due_at": t, "lock_at": t}, True))
            out.append(Case(f"lod page lock={t!r} {who} {course}", f"/api/v1/courses/{c}/pages/{s[course + '_page']}/date_details",
                            who, "PUT", h, {"lock_at": t, "unlock_at": t}, True))
            out.append(Case(f"web create due={t!r} {who} {course}", f"/courses/{c}/assignments", who, "POST", h,
                            {"assignment[title]": "Web", "assignment[due_at]": t, "assignment[lock_at]": t,
                             "assignment[submission_types]": "online_text_entry", "assignment[points_possible]": "2"}, True))
        out.append(Case(f"lod asg unlock only {who} {course}", f"/api/v1/courses/{c}/assignments/{a2}/date_details", who, "PUT", h,
                        {"unlock_at": "2026-03-01T00:00:00"}, True))
        out.append(Case(f"gradebook csv {who} {course}", f"/courses/{c}/gradebook_csv", who, "POST", h, {}, True))
        for lock in [None, "2026-05-01T04:00:00Z", "2026-05-01T00:00:00Z", "2026-05-01T06:00:00Z"]:
            for delayed in [None, "2030-05-01T15:30:00Z"]:
                var = {"contextId": str(c), "contextType": "Course", "title": "G", "message": "m", "published": True,
                       "isAnnouncement": False, "lockAt": lock, "delayedPostAt": delayed}
                out.append(Case(f"gql create lock={lock} delayed={delayed} {who} {course}", "/api/graphql", who, "POST",
                                {**h, "Content-Type": "application/json"}, None, True,
                                raw_body=_json.dumps({"operationName": "CreateDiscussionTopic", "variables": var, "query": _gql_doc()})))
                if who == "tutc" and course != "c_den":
                    out.append(Case(f"gql create student lock={lock} delayed={delayed} {course}", "/api/graphql", "stu", "POST",
                                    {**h, "Content-Type": "application/json"}, None, True,
                                    raw_body=_json.dumps({"operationName": "CreateDiscussionTopic", "variables": var, "query": _gql_doc()})))
    h = {**JSON_H, "X-Canvas-Test-Domain-Root-Account": str(s["root"])}
    c, a1 = s["c_ny"], s["c_ny_a1"]
    for who in ["stu", None]:
        out.append(Case(f"ov create {who}", f"/api/v1/courses/{c}/assignments/{a1}/overrides", who, "POST", h,
                        {"assignment_override[course_section_id]": str(s["c_ny_dsec"]), "assignment_override[due_at]": "2026-03-01T00:00:00"}, True))
        out.append(Case(f"lod asg {who}", f"/api/v1/courses/{c}/assignments/{s['c_ny_a2']}/date_details", who, "PUT", h,
                        {"due_at": "2026-03-01T00:00:00"}, True))
        out.append(Case(f"web create {who}", f"/courses/{c}/assignments", who, "POST", h, {"assignment[title]": "W"}, True))
        out.append(Case(f"gradebook csv {who}", f"/courses/{c}/gradebook_csv", who, "POST", h, {}, True))
    for course, root in [("c_utc", "root"), ("c_den", "root2")]:
        hh = {"X-Canvas-Test-Domain-Root-Account": str(s[root])}
        for who in [None, "stu", "tak"]:
            out.append(Case(f"self enroll {who} {course}", f"/enroll/{s[course + '_code']}", who, "GET", hh))
    # ErrorReport `session_id`: the request's log_session_id cookie, else none
    base = f"/api/v1/accounts/{s['root']}/unconfirmed_communication_channels/confirm"
    for cookie in [None, "log_session_id=0123456789abcdef0123456789abcdef"]:
        hh = dict(h, **({"Cookie": cookie} if cookie else {}))
        out.append(Case(f"error report cookie={bool(cookie)}", base, "admin", "POST", hh, {"after": "2026-13-45"}, True))
    return out

SETS["w17"] = w17
