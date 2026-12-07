"""Gate 1 cases for w19 time-c (run with timeparse/diff.py, CASES_DIR=here).
Viewers in UTC, Denver (DST), Kolkata (+05:30), Auckland, a Rails zone name,
an alias and an unknown stored zone."""
import base64, importlib.util, os, urllib.parse
_spec = importlib.util.spec_from_file_location("timeparse_cases", os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "timeparse", "cases.py"))
_tp = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(_tp)
Case, JSON_H = _tp.Case, _tp.JSON_H

ADMINS = ["sa_utc", "sa_den", "sa_kol", "sa_ak"]
STUDENTS = ["stu_kol", "stu_ak", "stu_den", "stu_mt", "stu_utc", "stu_odd"]

def q(**kw):
    return urllib.parse.urlencode(kw, doseq=True)

def audit(s):
    """Bookmarks print `created_at.to_s` in Time.zone and parse it back."""
    out = []
    tgt, c = s["tgt"], s["course"]
    for who in ADMINS:
        out.append(Case(f"auth user p1 {who}", f"/api/v1/audit/authentication/users/{tgt}?per_page=2", who, "GET", JSON_H))
        out.append(Case(f"auth login p1 {who}", f"/api/v1/audit/authentication/logins/{s['tgt_p']}?per_page=2", who, "GET", JSON_H))
        out.append(Case(f"auth account p1 {who}", f"/api/v1/audit/authentication/accounts/{s['root']}?per_page=2", who, "GET", JSON_H))
        out.append(Case(f"course p1 {who}", f"/api/v1/audit/course/courses/{c}?per_page=2", who, "GET", JSON_H))
        out.append(Case(f"grade p1 {who}", f"/api/v1/audit/grade_change/courses/{c}?per_page=2", who, "GET", JSON_H))
        # bookmarks written by hand: zoned, UTC, offset-only, a legacy string and junk
        for bm in ['["2026-11-01 19:30:00 +0530",4]', '["2026-11-01 14:00:00 UTC",4]', '["2026-11-01 01:30:00",3]',
                   '"2026-11-01 14:00:00 UTC"', '["garbage",4]', '["2026-11-01 14:00:00 UTC","4"]']:
            tok = base64.urlsafe_b64encode(bm.encode()).decode().rstrip("=")
            merged = base64.urlsafe_b64encode(('["public",' + bm + ']').encode()).decode().rstrip("=")
            out.append(Case(f"auth login bm {bm} {who}", f"/api/v1/audit/authentication/logins/{s['tgt_p']}?per_page=2&page=bookmark:{tok}", who, "GET", JSON_H))
            out.append(Case(f"auth user bm {bm} {who}", f"/api/v1/audit/authentication/users/{tgt}?per_page=2&page=bookmark:{merged}", who, "GET", JSON_H))
    for who in ["other", None]:
        out.append(Case(f"auth user {who}", f"/api/v1/audit/authentication/users/{tgt}?per_page=2", who, "GET", JSON_H))
        out.append(Case(f"course {who}", f"/api/v1/audit/course/courses/{c}?per_page=2", who, "GET", JSON_H))
    return out

def locks(s):
    """Lock explanations print in Time.zone."""
    out = []
    for who in STUDENTS + ["tgt"]:
        for i, cid in enumerate([s["course"], s["course_utc"]]):
            for pg in [s[f"lpage{i}"], s[f"lpage2_{i}"]]:
                out.append(Case(f"page api {pg} {who}", f"/api/v1/courses/{cid}/pages/{pg}", who, "GET", JSON_H))
                out.append(Case(f"page html {pg} {who}", f"/courses/{cid}/pages/{pg}", who, "GET"))
            out.append(Case(f"pages index c{i} {who}", f"/api/v1/courses/{cid}/pages?per_page=50", who, "GET", JSON_H))
            for a in [s[f"la{i}"], s[f"lb{i}"]]:
                out.append(Case(f"asg api {a} {who}", f"/api/v1/courses/{cid}/assignments/{a}", who, "GET", JSON_H))
            out.append(Case(f"asg index c{i} {who}", f"/api/v1/courses/{cid}/assignments?per_page=50", who, "GET", JSON_H))
    for who in ["stu_den", "stu_kol", "other"]:
        out.append(Case(f"group page api {who}", f"/api/v1/groups/{s['grp']}/pages/{s['gpage']}", who, "GET", JSON_H))
        out.append(Case(f"group page html {who}", f"/groups/{s['grp']}/pages/{s['gpage']}", who, "GET"))
    out.append(Case("page api anon", f"/api/v1/courses/{s['course']}/pages/{s['lpage0']}", None, "GET", JSON_H))
    return out

ZONES = ["America/Denver", "Mountain Time (US & Canada)", "Chennai", "Asia/Kolkata", "Asia/Calcutta", "Etc/UTC", "UTC", "GMT",
         "Europe/London", "Edinburgh", "US/Mountain", "Etc/GMT+5", "posix/America/Denver", "America/denver", " America/Denver",
         "Not/AZone", ""]

def zones(s):
    """Zone names through the time_zone_attribute writer and reader."""
    out = []
    root = s["root"]
    U = "SELECT id, time_zone FROM users ORDER BY id"
    A = "SELECT id, default_time_zone, settings FROM accounts ORDER BY id"
    for z in ZONES:
        k = repr(z)
        out.append(Case(f"user api tz {k}", f"/api/v1/users/{s['stu_den']}", "sa_utc", "PUT", JSON_H, {"user[time_zone]": z}, True, U))
        out.append(Case(f"profile tz {k}", "/profile", "stu_kol", "PUT", JSON_H, {"user[time_zone]": z}, True, U))
        out.append(Case(f"account api tz {k}", f"/api/v1/accounts/{root}", "sa_den", "PUT", JSON_H, {"account[default_time_zone]": z}, True, A))
        out.append(Case(f"account web tz {k}", f"/accounts/{root}", "sa_kol", "PUT", JSON_H, {"account[default_time_zone]": z}, True, A))
    for d in ["23:59", "11:30pm", "2026-11-01 01:30", "inherit", "garbage", "", "25:00", "1:5"]:
        for who in ["sa_den", "sa_kol"]:
            out.append(Case(f"account web due {d!r} {who}", f"/accounts/{root}", who, "PUT", JSON_H,
                            {"account[settings][default_due_time][value]": d}, True, A))
    for who in STUDENTS + ["sa_den"]:
        out.append(Case(f"user show tz {who}", f"/api/v1/users/{s[who]}?include[]=time_zone", "sa_utc", "GET", JSON_H))
        out.append(Case(f"user self tz {who}", "/api/v1/users/self?include[]=time_zone", who, "GET", JSON_H))
    out.append(Case("account show", f"/api/v1/accounts/{root}", "sa_den", "GET", JSON_H))
    out.append(Case("account api tz other", f"/api/v1/accounts/{root}", "other", "PUT", JSON_H, {"account[default_time_zone]": "Chennai"}, True, A))
    out.append(Case("account web tz anon", f"/accounts/{root}", None, "PUT", JSON_H, {"account[default_time_zone]": "Chennai"}, True, A))
    out.append(Case("user api tz other", f"/api/v1/users/{s['stu_den']}", "other", "PUT", JSON_H, {"user[time_zone]": "Chennai"}, True, U))
    return out

def discussions(s):
    """Topic lock explanations and announcement date windows in Time.zone."""
    out = []
    cu = s["course_utc"]
    for who in STUDENTS + ["sa_den", "sa_kol"]:
        out.append(Case(f"topic show {who}", f"/api/v1/courses/{cu}/discussion_topics/{s['ltopic']}", who, "GET", JSON_H))
        out.append(Case(f"topics index {who}", f"/api/v1/courses/{cu}/discussion_topics", who, "GET", JSON_H))
        out.append(Case(f"topic entries {who}", f"/api/v1/courses/{cu}/discussion_topics/{s['ltopic']}/entries", who, "GET", JSON_H))
        for sd, ed in [("2026-11-01", None), ("2026-10-31", "2026-11-01"), ("2026-11-01T00:00:00Z", None), ("2026-11-01T05:00:00", None),
                       ("2026/11/01", None), ("2026-02-31", None), ("garbage", None), ("2026-11-01", "garbage"), (None, None)]:
            p = {"context_codes[]": f"course_{cu}"}
            if sd: p["start_date"] = sd
            if ed: p["end_date"] = ed
            out.append(Case(f"announcements {sd} {ed} {who}", f"/api/v1/announcements?{q(**p)}", who, "GET", JSON_H))
    out.append(Case("topic show anon", f"/api/v1/courses/{cu}/discussion_topics/{s['ltopic']}", None, "GET", JSON_H))
    out.append(Case("topic show other", f"/api/v1/courses/{cu}/discussion_topics/{s['ltopic']}", "other", "GET", JSON_H))
    return out

def notify(s):
    """Broadcast messages render in each recipient's zone."""
    out = []
    cu = s["course_utc"]
    M = "SELECT user_id, subject, body, html_body FROM messages ORDER BY user_id, id"
    for who in ["sa_utc", "sa_den"]:
        out.append(Case(f"event create {who}", "/api/v1/calendar_events", who, "POST", JSON_H,
                        {"calendar_event[context_code]": f"course_{cu}", "calendar_event[title]": "New",
                         "calendar_event[start_at]": "2027-01-01T03:30:00Z", "calendar_event[end_at]": "2027-01-01T05:00:00Z"}, True, M))
        out.append(Case(f"event move {who}", f"/api/v1/calendar_events/{s['ev2']}", who, "PUT", JSON_H,
                        {"calendar_event[start_at]": "2026-03-08T09:30:00Z", "calendar_event[end_at]": "2026-03-08T10:00:00Z"}, True, M))
    out.append(Case("event create student", "/api/v1/calendar_events", "stu_den", "POST", JSON_H,
                    {"calendar_event[context_code]": f"course_{cu}", "calendar_event[title]": "S", "calendar_event[start_at]": "2027-01-01T03:30:00Z"}, True, M))
    return out

SETS = {"audit": audit, "locks": locks, "zones": zones, "notify": notify, "discussions": discussions}
