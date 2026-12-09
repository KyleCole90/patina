"""Gate 1 case sets for w20-submissions. Each set has authorized,
refused and logged-out requests."""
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


HTML = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"
ZIP_ROWS = "SELECT id, context_type, context_id, user_id, workflow_state, file_state, locked, display_name, content_type FROM attachments WHERE context_type = 'Assignment' ORDER BY id; SELECT tag, strand, singleton, priority, max_attempts, handler FROM delayed_jobs ORDER BY id"


def zip_json(s):
    base = f"/courses/{s['course']}/assignments/{s['a1']}/submissions"
    out = []
    for who in ["teacher", "s1", "outsider", None]:
        for suffix in [".json?zip=1&compile=1", ".json?zip=1", ".json", ".json?zip="]:
            out.append(Case(f"zip {who} {suffix}", base + suffix, who, write=who == "teacher", rows=ZIP_ROWS))
    e = f"/courses/{s['course']}/assignments/{s['a2']}/submissions.json?zip=1"
    out.append(Case("zip empty teacher", e, "teacher", write=True, rows=ZIP_ROWS))
    out.append(Case("zip bad asg", f"/courses/{s['course']}/assignments/999999/submissions.json?zip=1", "teacher"))
    out.append(Case("zip html accept", base + ".json?zip=1", "teacher", accept=HTML, write=True, rows=ZIP_ROWS))
    return out



def noaction(s):
    c, a = s["course"], s["a1"]
    out = []
    for who in ["teacher", None]:
        for m, path in [("DELETE", f"/courses/{c}/assignments/{a}/submissions/{s['s1']}"),
                        ("GET", f"/courses/{c}/assignments/{a}/submissions/{s['s1']}/edit"),
                        ("DELETE", f"/courses/{c}/submissions/{s['sub1']}"),
                        ("GET", f"/courses/{c}/submissions/{s['sub1']}/edit"),
                        ("DELETE", f"/accounts/{s['root']}/submissions/1"),
                        ("GET", f"/accounts/{s['root']}/submissions/1/edit")]:
            for acc in [HTML, "application/json"]:
                out.append(Case(f"noaction {m} {path} {who} {acc[:9]}", path, who, method=m, accept=acc,
                                headers={"X-CSRF-Token": "x"} if m != "GET" else {}))
    return out


def sg(s):
    c, big = s["course"], s["big"]
    out = []
    for who in ["teacher", "s1", None]:
        for q in [f"?assignment_id={s['a1']}", "", "?assignment_id=", "?assignment_id=abc", "?assignment_id=999999",
                  f"?assignment_id={s['a1']}abc", f"?assignment_id={s['a3']}"]:
            for fmt in ["", ".json"]:
                path = f"/courses/{c}/gradebook/speed_grader{fmt}{q}"
                out.append(Case(f"sg {who} {fmt}{q}", path, who, accept=HTML if not fmt else "application/json",
                                write=who == "teacher" and q.endswith(str(s["a3"]))))
        out.append(Case(f"sg big {who}", f"/courses/{big}/gradebook/speed_grader?assignment_id={s['ab']}", who, accept=HTML))
        out.append(Case(f"sg big json {who}", f"/courses/{big}/gradebook/speed_grader.json?assignment_id={s['ab']}", who))
    return out


def gb(s):
    c, big = s["course"], s["big"]
    out = []
    for who in ["teacher", "s1", None]:
        for path in [f"/courses/{c}/gradebook/history", f"/courses/{c}/gradebook_upload/new",
                     f"/courses/{c}/gradebook/submissions_upload/{s['a1']}",
                     f"/courses/{c}/gradebook/submissions_upload/abc",
                     f"/courses/{big}/gradebook/submissions_upload/{s['ab']}",
                     f"/courses/{c}/grades/abc", f"/courses/{c}/grades/+{s['s1']}", f"/courses/{c}/grades/0",
                     f"/courses/{c}/grades/{s['s1']}"]:
            out.append(Case(f"gb {who} {path}", path, who, accept=HTML))
    return out


def show(s):
    c = s["course"]
    out = []
    for who in ["teacher", "s1", None]:
        for aid in [s["a1"], 999999, s["dd"], "abc"]:
            for uid in [s["s1"], s["teacher"], 999999]:
                base = f"/courses/{c}/assignments/{aid}/submissions/{uid}"
                out.append(Case(f"show {who} {aid} {uid}", base, who, accept=HTML))
                out.append(Case(f"preview {who} {aid} {uid}", base + "?preview=1", who, accept=HTML))
    return out


def support(s):
    out = []
    paths = ["turnitin/md5", "turnitin/error2305", "turnitin/shard", "turnitin/pending", "turnitin/expired",
             "turnitin/assignment", f"turnitin/assignment?id={s['a1']}", "turnitin/assignment?id=999999",
             "turnitin/refresh_lti_attachment", f"turnitin/refresh_lti_attachment?submission_id={s['sub1']}",
             "turnitin/md5?after_time=2020-01-01", "turnitin/md5?after_time=garbage",
             "submission_lifecycle_manage/course", f"submission_lifecycle_manage/course?course_id={s['course']}",
             "plagiarism_platform/add_service", "plagiarism_platform/add_service?vendor_code=v&product_code=p&service=s&actions[]=get",
             f"plagiarism_platform/resubmit_for_assignment/{s['a1']}", "plagiarism_platform/resubmit_for_assignment/999999"]
    for who in ["sa", "teacher", None]:
        for p in paths:
            for acc in [HTML, "application/json"]:
                out.append(Case(f"support {who} {p} {acc[:9]}", "/api/v1/support_helpers/" + p, who, accept=acc,
                                write=who == "sa", rows="SELECT count(*) FROM delayed_jobs; SELECT id, cached_due_date FROM submissions ORDER BY id"))
    return out


def ra404(s):
    c = s["course"]
    out = []
    for who in ["teacher", "s1"]:
        for acc, hdr in [(HTML, {}), ("application/json", {"X-Requested-With": "XMLHttpRequest"})]:
            for m, path in [("POST", f"/courses/{c}/rubric_associations/999999/assessments"),
                            ("PUT", f"/courses/{c}/rubric_associations/999999/assessments/5"),
                            ("DELETE", f"/courses/{c}/rubric_associations/999999/assessments/5"),
                            ("POST", f"/courses/{c}/rubric_associations/999999/remind/5"),
                            ("GET", f"/courses/{c}/assignments/999999/rubric/assessments/export"),
                            ("POST", f"/courses/999999/rubric_associations/1/assessments"),
                            ("POST", f"/users/{s['s1']}/rubric_associations/999999/assessments"),
                            ("POST", f"/accounts/{s['root']}/rubric_associations/999999/assessments")]:
                out.append(Case(f"ra404 {who} {m} {path} {acc[:9]}", path, who, method=m, accept=acc, headers=hdr,
                                form={"rubric_assessment[user_id]": str(s["s1"])} if m != "GET" else None))
    return out


def noasg(s):
    c = s["course"]
    out = []
    for who in ["teacher", "s1", None]:
        for acc in [HTML, "application/json"]:
            out.append(Case(f"noasg create {who} {acc[:9]}", f"/courses/{c}/submissions", who, method="POST", accept=acc,
                            form={"submission[submission_type]": "online_text_entry", "submission[body]": "x"}, write=True))
            out.append(Case(f"noasg update {who} {acc[:9]}", f"/courses/{c}/submissions/{s['s1']}", who, method="PUT", accept=acc,
                            form={"submission[comment]": "x"}, write=True))
    return out




NOTIFY_ROWS = ("SELECT id, user_id, assignment_id, workflow_state, score, grade, excused, posted_at IS NOT NULL FROM submissions ORDER BY id; "
               "SELECT notification_id, user_id, workflow_state, subject FROM messages ORDER BY id; "
               "SELECT count(*) FROM notification_policies; SELECT count(*) FROM delayed_messages")


def notify(s):
    """Grading with Submission Graded/Grade Changed seeded (SEED=seed_notify.rb):
    Rust grades where Rails sends nothing, Rails serves the rest."""
    c = s["course"]
    out = []
    for who in ["teacher", "s1", None]:
        for name, cid, aid, uid, form in [
            ("manual", c, s["a4"], s["s1"], {"submission[posted_grade]": "7"}),
            ("manual excuse", c, s["a4"], s["s2"], {"submission[excuse]": "1"}),
            ("unpublished course", s["uc"], s["au"], s["s1"], {"submission[posted_grade]": "6"}),
            ("auto", c, s["a2"], s["s1"], {"submission[posted_grade]": "4"}),
            ("graded again", c, s["a1"], s["s1"], {"submission[posted_grade]": "9"}),
        ]:
            out.append(Case(f"notify {name} {who}", f"/api/v1/courses/{cid}/assignments/{aid}/submissions/{uid}", who,
                            method="PUT", form=form, write=True, rows=NOTIFY_ROWS))
    return out


def nonhash(s):
    """`params.require(:x).permit` on a param that isn't a hash: NoMethodError 500."""
    c = s["course"]
    out = []
    routes = [("POST", f"/api/v1/courses/{c}/late_policy", "late_policy"),
              ("PATCH", f"/api/v1/courses/{c}/late_policy", "late_policy"),
              ("POST", f"/api/v1/courses/{c}/gradebook_filters", "gradebook_filter"),
              ("POST", f"/api/v1/courses/{c}/custom_gradebook_columns", "column"),
              ("PUT", f"/api/v1/courses/{c}/gradebook_settings", "gradebook_settings")]
    for who in ["teacher", "s1", None]:
        for m, path, key in routes:
            for label, form, body in [("str", {key: "x"}, None), ("list", {key + "[]": "x"}, None),
                                      ("int", None, {key: 3}), ("float", None, {key: 1.5}), ("true", None, {key: True})]:
                out.append(Case(f"nonhash {who} {m} {path} {label}", path, who, method=m, form=form, json_body=body,
                                write=who == "teacher", rows="SELECT count(*) FROM late_policies; SELECT count(*) FROM gradebook_filters"))
    us = f"/courses/{c}/gradebook/update_submission"
    a1, s1 = str(s["a1"]), str(s["s1"])
    for who in ["teacher", "s1", None]:
        for label, form in [("subs str", {"submissions": "x"}), ("subs list", {"submissions[]": "x"}),
                            ("item str", {"submissions[0]": "x"}), ("item list", {"submissions[0][]": "x"}),
                            ("sub str", {"submission": "x"}), ("sub list", {"submission[]": "x"}),
                            ("blank subs", {"submissions": "", "submission[assignment_id]": a1, "submission[user_id]": s1, "submission[grade]": "5"}),
                            ("list of hashes", {"submissions[][assignment_id]": a1, "submissions[][user_id]": s1, "submissions[][grade]": "5"})]:
            for acc in [HTML, "application/json"]:
                out.append(Case(f"nonhash us {who} {label} {acc[:9]}", us, who, method="POST", form=form, accept=acc,
                                write=who == "teacher", rows="SELECT id, score, grade, workflow_state FROM submissions ORDER BY id"))
    return out


SETS = {"noasg": noasg, "ra404": ra404, "support": support, "zip_json": zip_json, "noaction": noaction, "sg": sg, "gb": gb, "show": show, "notify": notify, "nonhash": nonhash}
