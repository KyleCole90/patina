"""Gate 1 case sets for w25-other."""
from dataclasses import dataclass, field


@dataclass
class Case:
    name: str
    path: str
    who: str = None
    token: str = None
    method: str = "GET"
    accept: str = "application/json, text/javascript, */*; q=0.01"
    headers: dict = field(default_factory=dict)
    form: dict = None
    json_body: object = None
    write: bool = False
    rows: object = None
    raw_body: bytes = None


HTML = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"
SETS = {}

CC = "A8000000-0000-0000-0000-00000000000C"
PUB = "B1000000-0000-0000-0000-000000000001"


def ab(s):
    """AcademicBenchmark import API (fakes.py); GATE_VARIANT picks the config."""
    out = []
    for who in ["sa", "admin", "teacher", None]:
        out.append(Case(f"available {who}", "/api/v1/global/outcomes_import/available", who))
    out.append(Case("status old", f"/api/v1/global/outcomes_import/migration_status/{s['old_cm']}", "sa"))
    out.append(Case("status missing", "/api/v1/global/outcomes_import/migration_status/999999", "sa"))
    imp = "/api/v1/global/outcomes_import"
    forms = {
        "authority": {"guid": CC},
        "publication": {"guid": PUB},
        "unknown guid": {"guid": "C9999999-0000-0000-0000-000000000000"},
        "bad guid": {"guid": "nope"},
        "no guid": {},
        "options": {"guid": CC, "calculation_method": "n_mastery", "calculation_int": "0x5",
                    "mastery_points": " 3 ", "points_possible": "1_0",
                    "ratings[][description]": "Good", "ratings[][points]": "3"},
        "sda": {"guid": CC, "calculation_method": "standard_decaying_average", "calculation_int": "65"},
        "bad method": {"guid": CC, "calculation_method": "median"},
        "bad int": {"guid": CC, "calculation_method": "decaying_average", "calculation_int": "100"},
        "int for highest": {"guid": CC, "calculation_method": "highest", "calculation_int": "1"},
        "bad mastery": {"guid": CC, "mastery_points": "3.5"},
        "ratings not array": {"guid": CC, "ratings": "x"},
        "rating no desc": {"guid": CC, "ratings[][points]": "3"},
        "rating bad points": {"guid": CC, "ratings[][description]": "a", "ratings[][points]": "x"},
    }
    for name, form in forms.items():
        out.append(Case(f"import {name}", imp, "sa", method="POST", form=form, write=True))
    out.append(Case("import teacher", imp, "teacher", method="POST", form={"guid": CC}, write=True))
    out.append(Case("import anon", imp, None, method="POST", form={"guid": CC}, write=True))
    out.append(Case("import json options", imp, "sa", method="POST", write=True,
                    json_body={"guid": CC, "calculation_method": "decaying_average", "calculation_int": 70,
                               "mastery_points": 2.9, "ratings": [{"description": "x", "points": 1}]}))
    return out


SETS["ab"] = ab


def os_cases(s):
    """Outcomes Service fakes (fakes.py); GATE_VARIANT picks the config."""
    out = []
    if "course" not in s:
        return out
    c, st, o1, nq = s["course"], s["student"], s["o1"], s["nq"]
    base = f"/api/v1/courses/{c}"
    for who in ["teacher", "student", None]:
        out.append(Case(f"alignments student {who}", f"{base}/outcome_alignments?student_id={st}", who))
    out.append(Case("alignments student+asg", f"{base}/outcome_alignments?student_id={st}&assignment_id={nq}", "teacher"))
    out.append(Case("alignments missing user", f"{base}/outcome_alignments?student_id=999999", "teacher"))
    out.append(Case("results include outcomes", f"{base}/outcome_results?include[]=outcomes&include[]=outcomes.alignments", "teacher"))
    out.append(Case("rollups include outcomes", f"{base}/outcome_rollups?include[]=outcomes", "teacher"))
    out.append(Case("mastery alignment dists", f"{base}/outcome_mastery_distribution?include[]=alignment_distributions", "teacher"))
    out.append(Case("mastery alignment dists unpublished", f"{base}/outcome_mastery_distribution?include[]=alignment_distributions&show_unpublished_assignments=true", "teacher"))
    out.append(Case("contributing", f"{base}/outcomes/{o1}/contributing_scores", "teacher"))
    out.append(Case("contributing unpublished", f"{base}/outcomes/{o1}/contributing_scores?show_unpublished_assignments=true", "teacher"))
    out.append(Case("contributing o2", f"{base}/outcomes/{s['o2']}/contributing_scores?only_assignment_alignments=true", "teacher"))
    for who in ["student", None]:
        out.append(Case(f"results no filter {who}", f"{base}/outcome_results", who))
    out.append(Case("results own", f"{base}/outcome_results?user_ids[]={st}", "student"))
    out.append(Case("results paginated", f"{base}/outcome_results?per_page=1&page=2", "teacher"))
    out.append(Case("results alignments", f"{base}/outcome_results?include[]=alignments&include[]=assignments", "teacher"))
    out.append(Case("rollups alignments", f"{base}/outcome_rollups?include[]=alignments", "teacher"))
    out.append(Case("rollups aggregate", f"{base}/outcome_rollups?aggregate=course", "teacher"))
    return out


SETS["os"] = os_cases


def a11y(s):
    """Accessibility checks and fix previews on pages deeper than Ruby's stack."""
    out = []
    if not s.get("a11y"):
        return out
    c, pages = s["a11y"]["course"], s["a11y"]["pages"]
    for name, pid in pages.items():
        out.append(Case(f"scan {name}", f"/api/v1/courses/{c}/pages/{pid}/accessibility/scan", "teacher",
                        method="POST", write=True))
    for name in [n for n in ["img1011", "img1012"] if n in pages]:
        depth = int(name[3:])
        form = {"rule": "img-alt", "content_type": "Page", "content_id": str(pages[name]), "value": "cat",
                "path": "." + "/div" * depth + "/img"}
        out.append(Case(f"preview {name}", f"/courses/{c}/accessibility/preview", "teacher", method="POST", form=form))
        out.append(Case(f"preview whole {name}", f"/courses/{c}/accessibility/preview", "teacher", method="POST",
                        form={k: v for k, v in form.items() if k != "path"}))
    out.append(Case("scan logged out", f"/api/v1/courses/{c}/pages/{next(iter(pages.values()))}/accessibility/scan", None,
                    method="POST", write=True))
    for name, aid in s["a11y"].get("assignments", {}).items():
        out.append(Case(f"scan asg {name}", f"/api/v1/courses/{c}/assignments/{aid}/accessibility/scan", "teacher",
                        method="POST", write=True))
    for name, aid in s["a11y"].get("announcements", {}).items():
        out.append(Case(f"scan ann {name}", f"/api/v1/courses/{c}/announcements/{aid}/accessibility/scan", "teacher",
                        method="POST", write=True))
    for name, tid in s["a11y"].get("topics", {}).items():
        out.append(Case(f"scan topic {name}", f"/api/v1/courses/{c}/discussion_topics/{tid}/accessibility/scan",
                        "teacher", method="POST", write=True))
    if "course2" in s["a11y"]:
        for name, cid in [("syl300", c), ("syl200", s["a11y"]["course2"])]:
            out.append(Case(f"scan {name}", f"/api/v1/courses/{cid}/syllabus/accessibility/scan", "teacher",
                            method="POST", write=True))
    return out


SETS["a11y"] = a11y


def quiz_destroy(s):
    return [
        Case(f"{route} delete {kind} {who}", f"{prefix}/courses/{s['course']}/quizzes/{qid}",
             who, method="DELETE", write=True)
        for route, prefix in (("api", "/api/v1"), ("web", ""))
        for kind, qid in s["quizzes"].items()
        for who in (["teacher", "student", None] if kind == "plain" else ["teacher"])
    ]


SETS["quiz_destroy"] = quiz_destroy


def vericite(s):
    path = f"/courses/{s['course']}/assignments/{s['assignment']}/submissions/{s['student']}"
    return [Case(f"VeriCite {who}", path, who, accept=HTML, write=True)
            for who in ["teacher", "student", "plain", None]]


SETS["vericite"] = vericite


def turnitin(s):
    base = "/api/v1/support_helpers/turnitin/"
    out = [Case("repair " + k, base + k, "sa", write=True) for k in ["pending", "md5", "error2305", "shard"]]
    out.extend(Case("repair " + k, base + f"assignment?id={s['repairs'][k]}", "sa", write=True)
               for k in ["course", "create", "update"])
    out.extend(Case(f"repair {who}", base + "md5", who, write=True) for who in ["teacher", None])
    return out


SETS["turnitin"] = turnitin


def tii_attachment(s):
    base = f"/api/v1/support_helpers/turnitin/refresh_lti_attachment?submission_id={s['submission']}"
    return [Case(f"attachment {kind} {who}", base + f"&attachment_id={aid}", who, write=True)
            for kind, aid in s["attachments"].items() for who in (["sa", "teacher", None] if kind == "file" else ["sa"])]


SETS["tii_attachment"] = tii_attachment


def jwks(s):
    return [Case(f"{path} {mode}", path, who, accept=accept, headers=headers, write=True)
            for path in ("/api/lti/security/jwks", "/internal/services/jwks", "/login/oauth2/jwks")
            for mode, who, accept, headers in [("anon", None, "application/json", {}),
                                              ("html", "teacher", HTML, {}),
                                              ("xhr", "teacher", "application/json", {"X-Requested-With": "XMLHttpRequest"})]]


SETS["jwks"] = jwks


def notify_grade(s):
    base = f"/api/v1/courses/{s['course']}/assignments/{s['assignment']}/submissions/"
    targets = list(s["students"].items()) + [("denied", s["students"]["default"]), ("anon", s["students"]["default"])]
    return [Case(f"grade {kind}", base + str(uid), {"denied": "plain", "anon": None}.get(kind, "teacher"),
                 method="PUT", form={"submission[posted_grade]": "8"}, write=True) for kind, uid in targets]


SETS["notify_grade"] = notify_grade
SETS["notify_grade_limit"] = notify_grade


def a11y_fixes(s):
    return [Case(f"fix {kind} {who}", f"/courses/{s['course']}/accessibility_issues/{issue}", who,
                 method="PATCH", form={"workflow_state": "resolved", "value": "cat"}, write=True)
            for kind, issue in s["issues"].items() for who in ["teacher", "plain", None]]


SETS["a11y_fixes"] = a11y_fixes


def wiki_notice(s):
    path = f"/api/v1/courses/{s['course']}/pages/{s['page']}"
    bodies = {"links": '<a href="/courses/1">Home</a> <img src="/a.png" alt="cat">',
              "table": "<table><tr><td>Cell</td></tr></table>"}
    return [Case(f"wiki {kind} {who}", path, who, method="PUT", write=True,
                 form={"wiki_page[body]": body, "wiki_page[notify_of_update]": "true"})
            for kind, body in bodies.items() for who in ["teacher", "plain", None]]


SETS["wiki_notice"] = wiki_notice

def module_publish(s):
    path = f"/api/v1/courses/{s['course']}/modules/{s['mod']}/items/{s['item']}/done"
    return [Case(f"complete {who}", path, who, method="PUT", write=True)
            for who in ("student", "plain", None)]


SETS["module_publish"] = module_publish
SETS["module_publish_graded"] = module_publish
SETS["module_publish_bad"] = module_publish


def bad_zone(s):
    out = [Case(f"profile {who}", "/api/v1/users/self/profile", who) for who in ("teacher", "admin", None)]
    for who in ("admin", "teacher", None):
        out.append(Case(f"create user {who}", f"/api/v1/accounts/{s['root']}/users", who, method="POST",
                        form={"user[name]": "Unknown Zone", "user[time_zone]": "Nowhere/Unknown",
                              "pseudonym[unique_id]": "unknown.zone@example.com"}, write=True))
    return out


SETS["bad_zone"] = bad_zone


def rescue_body(s):
    path = f"/api/v1/courses/{s['course']}/reports/grade_export_csv"
    fields = {"a": "grade", "password": "hidden"}
    return [Case("last form", path, "teacher", form=fields, write=True),
            Case("last json", path, "teacher", json_body=fields, write=True),
            Case("last anon", path, json_body=fields, write=True)]


SETS["rescue_body"] = rescue_body


def summary(s):
    out = wiki_notice(s)
    out.append(Case("group join", f"/api/v1/groups/{s['group']}/memberships", "teacher", method="POST",
                    form={"user_id": str(s["student"])}, write=True))
    for announcement in ("true", "false"):
        out.append(Case(f"topic {announcement}", f"/api/v1/courses/{s['course']}/discussion_topics", "teacher", method="POST", write=True,
                        form={"title": "Reading", "message": "A <b>new</b> topic.", "is_announcement": announcement, "published": "true"}))
    out.append(Case("event new", "/api/v1/calendar_events", "teacher", method="POST", write=True,
                    form={"calendar_event[context_code]": f"course_{s['course']}", "calendar_event[title]": "Meeting",
                          "calendar_event[start_at]": "2026-05-18T15:00:00Z", "calendar_event[end_at]": "2026-05-18T16:00:00Z"}))
    return out


SETS["summary"] = summary


def comments_pdf(s):
    cases = [Case(f"pdf {label}", f"/submissions/{sub}/comments", "teacher", accept="application/pdf")
             for label, sub in s["pdf"].items()]
    for who in ["student", None]:
        cases.append(Case(f"pdf denied {who}", f"/submissions/{s['pdf']['cjk']}/comments", who, accept="application/pdf"))
    return cases


SETS["comments_pdf"] = comments_pdf


def jwt_config(s):
    prefix = f"/api/v1/courses/{s['course']}"
    return [Case(f"{name} {who}", prefix + path, who, write=(name == "assignment" and who == "teacher"))
            for name, path in [("assignment", f"/assignments/{s['assignment']}"),
                               ("topic", f"/discussion_topics/{s['topic']}"), ("modules", "/modules")]
            for who in ("teacher", "plain", None)]


SETS["jwt_config"] = jwt_config


def blackout_dates(s):
    path = f"/api/v1/courses/{s['course']}/blackout_dates"

    def create(date, who):
        return Case(f"blackout {date} {who}", path, who, method="POST", write=True,
                    json_body={"blackout_date": {"event_title": "Break", "start_date": date, "end_date": date}})

    return [create(date, "teacher") for date in ("1400-03-01", "1500-02-29", "1582-10-05", "1582-10-15",
                                                  "2026-02-29", "10000-01-01", "0001-02-01")] + [
        create("1400-03-01", who) for who in ("plain", None)]


SETS["blackout_dates"] = blackout_dates


def historical_dates(s):
    course = f"/api/v1/courses/{s['course']}"
    path = course + "/blackout_dates"
    cases = blackout_dates(s)
    for label, uri in [
        ("course audit", f"/api/v1/audit/course/courses/{s['course']}"),
        ("grade audit", f"/api/v1/audit/grade_change/courses/{s['course']}"),
        ("auth audit", f"/api/v1/audit/authentication/users/{s['teacher']}"),
        ("page views", f"/api/v1/users/{s['teacher']}/page_views"),
        ("messages", f"/api/v1/comm_messages?user_id={s['teacher']}"),
        ("courses", f"/api/v1/accounts/{s['root']}/courses"),
    ]:
        query = "starts_before=262143-01-01&ends_after=-0001-01-01" if label == "courses" else "start_time=-0001-01-01&end_time=262143-01-01"
        for who in ["sa", "plain", None]:
            cases.append(Case(f"wide {label} {who}", uri + ("&" if "?" in uri else "?") + query, who))
    cases.append(Case("wide attendance read", course + "/enrollments", "teacher", write=True))
    for d, who in [(d, "teacher") for d in ["262143-01-01", "294276-12-31T23:59:59.999999Z", "0000-01-01",
                                            "-0001-01-01", "262143-01-01T00:00:00+03:00", "not a date"]] + [
            ("262143-01-01", "plain"), ("262143-01-01", None)]:
        cases.append(Case(f"attendance {d} {who}", f"{course}/users/{s['teacher']}/last_attended", who,
                          method="PUT", write=True, json_body={"date": d}))
    for d in ["-0001-01-01", "0000-02-29", "262143-01-01", "5874897-12-31", "5874898-01-01", "-4713-01-01"]:
        cases.append(Case(f"extended blackout {d}", path, "teacher", method="POST", write=True,
                          json_body={"blackout_date": {"start_date": d, "end_date": d, "event_title": "Holiday"}}))
    cases += [Case("stored blackouts", path, "teacher"),
              Case("update BCE", f"{path}/{s['blackout']}", "teacher", method="PUT", write=True,
                   json_body={"blackout_date": {"end_date": "262143-01-01"}}),
              Case("replace dates", path, "teacher", method="PUT", write=True,
                   json_body={"blackout_dates": [{"start_date": "0000-12-31", "end_date": "262143-01-01", "event_title": "New"}]})]
    for d in ["1500-02-28", "1582-10-04", "262143-01-01", "-0001-01-01", "1582-10-08"]:
        pace = {"start_date": d, "exclude_weekends": False,
                "course_pace_module_items_attributes": [{"module_item_id": s["tag"], "duration": 1}]}
        cases.append(Case(f"compress {d}", course + "/course_pacing/compress_dates", "teacher",
                          method="POST", json_body={"course_pace": pace}, write=True))
    for d, who in [(d, "teacher") for d in ["1500-02-28", "1582-10-04", "0000-01-01", "-0001-01-01", "262143-01-01"]] + [
            ("1500-02-28", "plain"), ("1500-02-28", None)]:
        event = {"context_code": f"course_{s['course']}", "title": "Series", "start_at": d + "T09:00:00Z",
                 "end_at": d + "T10:00:00Z", "rrule": "FREQ=DAILY;INTERVAL=1;COUNT=3"}
        cases.append(Case(f"series {d} {who}", "/api/v1/calendar_events", who, method="POST",
                          json_body={"calendar_event": event}, write=True))
    for who in ["teacher", "plain", None]:
        events = [{"start_at": d + "T09:00:00Z", "end_at": d + "T10:00:00Z"}
                  for d in ["-0001-01-01", "262143-01-01", "262543-01-01"]]
        cases.append(Case(f"extended timetable {who}", course + "/calendar_events/timetable_events", who,
                          method="POST", json_body={"events": events}, write=True))
    for who in ["sa", "plain", None]:
        cases.append(Case(f"extended deleted bound {who}",
                          f"/api/v1/conversations/deleted?user_id[]={s['teacher']}&deleted_before=262143-01-01",
                          who, write=True))
        cases.append(Case(f"extended channel report {who}",
                          f"/api/v1/accounts/{s['root']}/unconfirmed_communication_channels.csv?before=262143-01-01",
                          who, accept="text/csv", write=True))
        cases.append(Case(f"extended announcement bound {who}",
                          f"/api/v1/announcements?context_codes[]=course_{s['course']}&start_date=262143-01-01%0A2020-01-01",
                          who, write=True))
    for who in ["teacher", "plain", None]:
        quiz = {"title": "Far future", "quiz_type": "practice_quiz", "due_at": "262143-01-01",
                "lock_at": "294276-12-31T23:59:59Z"}
        cases.append(Case(f"extended quiz {who}", course + "/quizzes", who, method="POST",
                          json_body={"quiz": quiz}, write=True))
    return cases


SETS["historical_dates"] = historical_dates
