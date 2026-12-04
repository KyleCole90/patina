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
