"""Gate 1 case sets for w21-submissions."""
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
WHAT_IF_ROWS = "SELECT id, student_entered_score, updated_at FROM submissions ORDER BY id"
DOCVIEWER_ROWS = (
    "SELECT id, assignment_id, user_id, submission_id, canvadoc_id, event_type, payload FROM anonymous_or_moderation_events ORDER BY id; "
    "SELECT id, assignment_id, user_id, slot_taken FROM moderation_graders ORDER BY id"
)


def what_if(s):
    out = []
    # Update: valid scores, edge cases, weighted, manual/excused, null/nil
    for label, sid, body in [
        ("int 10", s["sub1"], {"student_entered_score": 10}),
        ("float round", s["sub1"], {"student_entered_score": 8.556}),
        ("neg", s["sub1"], {"student_entered_score": -10}),
        ("extra credit", s["sub1"], {"student_entered_score": 25}),
        ("zero", s["sub1"], {"student_entered_score": 0}),
        ("str float", s["sub1"], {"student_entered_score": "7.5"}),
        ("str null", s["sub1"], {"student_entered_score": "null"}),
        ("json null", s["sub1"], {"student_entered_score": None}),
        ("str nil", s["sub1"], {"student_entered_score": "nil"}),
        ("manual unposted", s["sub_man"], {"student_entered_score": 9}),
        ("excused sub", s["sub_exc"], {"student_entered_score": 12}),
        ("weighted", s["wsub1"], {"student_entered_score": 9}),
        ("weighted null", s["wsub1"], {"student_entered_score": None}),
    ]:
        out.append(Case(
            f"what_if update {label}",
            f"/api/v1/submissions/{sid}/what_if_grades",
            "s1",
            method="PUT",
            json_body=body,
            write=True,
            rows=WHAT_IF_ROWS,
        ))
    # .json suffix
    out.append(Case(
        "what_if update .json",
        f"/api/v1/submissions/{s['sub1']}/what_if_grades.json",
        "s1",
        method="PUT",
        json_body={"student_entered_score": 8},
        write=True,
        rows=WHAT_IF_ROWS,
    ))
    # Validation errors (400)
    for label, body in [
        ("missing param", {}),
        ("non-numeric", {"student_entered_score": "abcd"}),
        ("empty str", {"student_entered_score": ""}),
        ("bool", {"student_entered_score": True}),
    ]:
        out.append(Case(
            f"what_if bad {label}",
            f"/api/v1/submissions/{s['sub1']}/what_if_grades",
            "s1",
            method="PUT",
            json_body=body,
        ))
    # Not found / unauthorized / logged out
    out.append(Case("what_if invalid id", "/api/v1/submissions/invalid/what_if_grades", "s1", method="PUT", json_body={"student_entered_score": 5}))
    out.append(Case("what_if missing id", "/api/v1/submissions/999999/what_if_grades", "s1", method="PUT", json_body={"student_entered_score": 5}))
    out.append(Case("what_if other student", f"/api/v1/submissions/{s['sub_s2']}/what_if_grades", "s1", method="PUT", json_body={"student_entered_score": 5}))
    out.append(Case("what_if teacher", f"/api/v1/submissions/{s['sub1']}/what_if_grades", "teacher", method="PUT", json_body={"student_entered_score": 5}))
    out.append(Case("what_if concluded student", f"/api/v1/submissions/{s['csub1']}/what_if_grades", "s1", method="PUT", json_body={"student_entered_score": 5}, write=True, rows=WHAT_IF_ROWS))
    out.append(Case("what_if unpub assignment 403", f"/api/v1/submissions/{s['sub_unpub']}/what_if_grades", "s1", method="PUT", json_body={"student_entered_score": 5}))
    out.append(Case("what_if logged out", f"/api/v1/submissions/{s['sub1']}/what_if_grades", None, method="PUT", json_body={"student_entered_score": 5}))
    # Reset for course
    out.append(Case("what_if reset course", f"/api/v1/courses/{s['course']}/what_if_grades/reset", "s1", method="PUT", write=True, rows=WHAT_IF_ROWS))
    out.append(Case("what_if reset weighted", f"/api/v1/courses/{s['wcourse']}/what_if_grades/reset.json", "s1", method="PUT", write=True, rows=WHAT_IF_ROWS))
    out.append(Case("what_if reset teacher", f"/api/v1/courses/{s['course']}/what_if_grades/reset", "teacher", method="PUT"))
    out.append(Case("what_if reset outsider", f"/api/v1/courses/{s['course']}/what_if_grades/reset", "outsider", method="PUT"))
    out.append(Case("what_if reset concluded", f"/api/v1/courses/{s['ccourse']}/what_if_grades/reset", "s1", method="PUT"))
    out.append(Case("what_if reset missing", "/api/v1/courses/999999/what_if_grades/reset", "s1", method="PUT"))
    out.append(Case("what_if reset logged out", f"/api/v1/courses/{s['course']}/what_if_grades/reset", None, method="PUT"))
    return out


def docviewer(s):
    tok = s["jwt_valid"]
    def payload(uid, doc, ev=None, token=tok):
        d = {"token": token, "canvas_user_id": uid, "document_id": doc}
        if ev is not None:
            d["docviewer_audit_event"] = ev
        return d

    good_ev = {
        "annotation_body": {"color": "", "content": "hi", "created_at": "", "modified_at": "", "page": "1", "type": "highlight"},
        "annotation_id": "23",
        "context": "ctx",
        "event_type": "highlight_created",
        "related_annotation_id": 1,
    }
    out = []
    # Auth errors
    out.append(Case("dv bad jwt", f"/submissions/{s['sub_anon']}/docviewer_audit_events.json", None, method="POST",
                    json_body=payload(s["teacher"], s["doc2"], good_ev, token="wrong")))
    out.append(Case("dv missing jwt", f"/submissions/{s['sub_anon']}/docviewer_audit_events.json", None, method="POST",
                    json_body={"canvas_user_id": s["teacher"], "document_id": s["doc2"], "docviewer_audit_event": good_ev}))
    # Non-anonymous non-moderated -> 406
    out.append(Case("dv plain 406", f"/submissions/{s['sub_plain']}/docviewer_audit_events.json", None, method="POST",
                    json_body=payload(s["teacher"], s["doc1"], good_ev)))
    # Not found cases
    out.append(Case("dv bad sub 404", "/submissions/999999/docviewer_audit_events.json", None, method="POST",
                    json_body=payload(s["teacher"], s["doc1"], good_ev)))
    out.append(Case("dv bad doc 404", f"/submissions/{s['sub_anon']}/docviewer_audit_events.json", None, method="POST",
                    json_body=payload(s["teacher"], "bad_doc_id", good_ev)))
    out.append(Case("dv bad user 404", f"/submissions/{s['sub_anon']}/docviewer_audit_events.json", None, method="POST",
                    json_body=payload(999999, s["doc2"], good_ev)))
    # Missing docviewer_audit_event -> 400
    out.append(Case("dv missing param 400", f"/submissions/{s['sub_anon']}/docviewer_audit_events.json", None, method="POST",
                    json_body=payload(s["teacher"], s["doc2"], None)))
    # Invalid event_type / blank annotation_body -> 422
    bad_ev = dict(good_ev, event_type="miscellaneous_created")
    out.append(Case("dv bad event_type 422", f"/submissions/{s['sub_anon']}/docviewer_audit_events.json", None, method="POST",
                    json_body=payload(s["teacher"], s["doc2"], bad_ev)))
    blank_body_ev = dict(good_ev, annotation_body={})
    out.append(Case("dv blank body 422", f"/submissions/{s['sub_anon']}/docviewer_audit_events.json", None, method="POST",
                    json_body=payload(s["teacher"], s["doc2"], blank_body_ev)))
    # Success cases (writes!)
    out.append(Case("dv anon latest .json", f"/submissions/{s['sub_anon']}/docviewer_audit_events.json", None, method="POST",
                    json_body=payload(s["teacher"], s["doc2"], good_ev), write=True, rows=DOCVIEWER_ROWS))
    out.append(Case("dv anon older version no ext", f"/submissions/{s['sub_anon']}/docviewer_audit_events", None, method="POST",
                    accept="application/json", json_body=payload(s["teacher"], s["doc1"], good_ev), write=True, rows=DOCVIEWER_ROWS))
    out.append(Case("dv anon non-json accept 406", f"/submissions/{s['sub_anon']}/docviewer_audit_events", None, method="POST",
                    accept=HTML, json_body=payload(s["teacher"], s["doc1"], good_ev), write=True, rows=DOCVIEWER_ROWS))
    out.append(Case("dv student annot no attempt", f"/submissions/{s['sub_sa']}/docviewer_audit_events.json", None, method="POST",
                    json_body=payload(s["teacher"], s["doc1"], good_ev), write=True, rows=DOCVIEWER_ROWS))
    out.append(Case("dv mod open slot ta1", f"/submissions/{s['sub_mod']}/docviewer_audit_events.json", None, method="POST",
                    json_body=payload(s["ta1"], s["doc1"], good_ev), write=True, rows=DOCVIEWER_ROWS))
    out.append(Case("dv mod existing slot_false ta1", f"/submissions/{s['sub_mod_slot']}/docviewer_audit_events.json", None, method="POST",
                    json_body=payload(s["ta1"], s["doc1"], good_ev), write=True, rows=DOCVIEWER_ROWS))
    out.append(Case("dv mod full ta2 403", f"/submissions/{s['sub_mod_full']}/docviewer_audit_events.json", None, method="POST",
                    json_body=payload(s["ta2"], s["doc1"], good_ev), write=True, rows=DOCVIEWER_ROWS))
    out.append(Case("dv mod full final_grader", f"/submissions/{s['sub_mod_full']}/docviewer_audit_events.json", None, method="POST",
                    json_body=payload(s["teacher"], s["doc1"], good_ev), write=True, rows=DOCVIEWER_ROWS))
    out.append(Case("dv mod full admin", f"/submissions/{s['sub_mod_full']}/docviewer_audit_events.json", None, method="POST",
                    json_body=payload(s["admin"], s["doc1"], good_ev), write=True, rows=DOCVIEWER_ROWS))
    out.append(Case("dv mod full student", f"/submissions/{s['sub_mod_full']}/docviewer_audit_events.json", None, method="POST",
                    json_body=payload(s["s1"], s["doc1"], good_ev), write=True, rows=DOCVIEWER_ROWS))
    out.append(Case("dv mod full outsider 404", f"/submissions/{s['sub_mod_full']}/docviewer_audit_events.json", None, method="POST",
                    json_body=payload(s["outsider"], s["doc1"], good_ev), write=True, rows=DOCVIEWER_ROWS))
    out.append(Case("dv mod published ta2", f"/submissions/{s['sub_mod_pub']}/docviewer_audit_events.json", None, method="POST",
                    json_body=payload(s["ta2"], s["doc1"], good_ev), write=True, rows=DOCVIEWER_ROWS))
    return out


NOTIFY_ROWS = (
    "SELECT id, user_id, assignment_id, workflow_state, score, grade, excused, posted_at IS NOT NULL FROM submissions ORDER BY id; "
    "SELECT notification_id, \"to\", subject, workflow_state FROM messages ORDER BY \"to\", notification_id; "
    "SELECT notification_id, communication_channel_id, frequency FROM notification_policies ORDER BY notification_id, communication_channel_id; "
    "SELECT communication_channel_id, notification_policy_id, send_at, link, summary FROM delayed_messages ORDER BY communication_channel_id, id"
)


def notify_send(s):
    c = s["course"]
    out = []
    for label, aid, uid, form in [
        ("fresh grade s1+obs", s["a_fresh"], s["s1"], {"submission[posted_grade]": "8"}),
        ("fresh excuse s1+obs", s["a_fresh"], s["s1"], {"submission[excuse]": "1"}),
        ("fresh grade s2 daily+tz", s["a_fresh"], s["s2"], {"submission[posted_grade]": "9"}),
        ("regrade old s1+obs", s["a_regrade_old"], s["s1"], {"submission[posted_grade]": "15"}),
        ("regrade old s2 scores+tz", s["a_regrade_old"], s["s2"], {"submission[posted_grade]": "18"}),
        ("regrade recent s1+obs", s["a_regrade_recent"], s["s1"], {"submission[posted_grade]": "7"}),
        ("manual no send", s["a_manual"], s["s1"], {"submission[posted_grade]": "6"}),
    ]:
        out.append(Case(
            f"notify {label}",
            f"/api/v1/courses/{c}/assignments/{aid}/submissions/{uid}",
            "teacher",
            method="PUT",
            form=form,
            write=True,
            rows=NOTIFY_ROWS,
        ))
    # Also test via gradebook update_submission
    out.append(Case(
        "notify gb fresh s1+obs",
        f"/courses/{c}/gradebook/update_submission.json",
        "teacher",
        method="POST",
        form={"submission[assignment_id]": str(s["a_fresh"]), "submission[user_id]": str(s["s1"]), "submission[grade]": "8"},
        write=True,
        rows=NOTIFY_ROWS,
    ))
    return out


def gb_brief(s):
    c = s["course"]
    out = []
    for who in ["teacher", "s1", "obs", "admin"]:
        out.append(Case(f"gb_brief grades {who}", f"/courses/{c}/grades/{s['s1']}", who, accept=HTML))
    return out


def zip_sender(s):
    c = s["course"]
    rows = "SELECT id, tag, priority, handler FROM delayed_jobs ORDER BY id; SELECT id, context_type, context_id, workflow_state, display_name FROM attachments ORDER BY id"
    return [
        Case("zip eportfolio export", f"/eportfolios/{s['ep']}/export", "s1", accept="application/json", write=True, rows=rows),
        Case("zip submissions index", f"/courses/{c}/assignments/{s['a_zip']}/submissions?zip=1", "teacher", accept="application/json", write=True, rows=rows),
    ]


def sg_overrides(s):
    c = s["course"]
    out = []
    for label, aid in [
        ("adhoc", s["a_ov_adhoc"]),
        ("only_one", s["a_ov_only_one"]),
        ("only_nil", s["a_ov_only_nil"]),
        ("sec_two", s["a_ov_sec_two"]),
    ]:
        for who in ["teacher", "ta_lim", "admin"]:
            out.append(Case(f"sg_ov {label} {who}", f"/courses/{c}/gradebook/speed_grader?assignment_id={aid}", who, accept=HTML))
    return out


def orphan_comment(s):
    c = s["course"]
    rows = "SELECT id, comment, draft FROM submission_comments ORDER BY id"
    out = []
    for label, cid in [("draft", s["c_orphan_draft"]), ("pub", s["c_orphan_pub"])]:
        for who in ["teacher", "s2"]:
            out.append(Case(f"orphan api update {label} {who}",
                            f"/api/v1/courses/{c}/assignments/{s['a_zip']}/submissions/{s['s1']}/comments/{cid}",
                            who, method="PUT", form={"comment": "edited"}, write=True, rows=rows))
            out.append(Case(f"orphan api destroy {label} {who}",
                            f"/api/v1/courses/{c}/assignments/{s['a_zip']}/submissions/{s['s1']}/comments/{cid}",
                            who, method="DELETE", write=True, rows=rows))
            out.append(Case(f"orphan web update {label} {who}",
                            f"/submission_comments/{cid}.json",
                            who, method="PUT", form={"submission_comment[comment]": "edited"}, write=True, rows=rows))
            out.append(Case(f"orphan web destroy {label} {who}",
                            f"/submission_comments/{cid}.json",
                            who, method="DELETE", write=True, rows=rows))
    return out


def plagiarism_brief(s):
    c = s["course_plag"]
    out = []
    for label, aid in [("tii", s["a_tii"]), ("vc", s["a_vc"])]:
        for who in ["teacher", "s2"]:
            out.append(Case(f"plag show {label} {who}", f"/courses/{c}/assignments/{aid}/submissions/{s['s2']}", who, accept=HTML))
    return out


def sg_wave_c(s):
    c_sg = s["c_sg"]
    a_sg = s["a_sg"]
    c_mod = s["c_mod"]
    a_mod = s["a_mod"]
    ra = s["ra_assoc"]
    pref_rows = "SELECT user_id, key, sub_key, value FROM user_preference_values ORDER BY id"
    pg_rows = "SELECT id, submission_id, scorer_id, final, score FROM moderated_grading_provisional_grades ORDER BY id"
    return [
        Case("sg_c html auto group + kaltura + prof + rce", f"/courses/{c_sg}/gradebook/speed_grader?assignment_id={a_sg}", "t1", accept=HTML, write=True, rows=pref_rows),
        Case("sg_c html student_id switches group", f"/courses/{c_sg}/gradebook/speed_grader?assignment_id={a_sg}&student_id={s['s2']}", "t1", accept=HTML, write=True, rows=pref_rows),
        Case("sg_c json filtered group", f"/courses/{c_sg}/gradebook/speed_grader.json?assignment_id={a_sg}", "t1"),
        Case("sg_c ra missing assessment_type", f"/courses/{c_mod}/rubric_associations/{ra}/assessments", "t1", method="POST",
             form={"rubric_assessment[user_id]": str(s["s1"]), "rubric_assessment[criterion_crit_1][points]": "10"}, write=True),
        Case("sg_c ra max graders reached", f"/courses/{c_mod}/rubric_associations/{ra}/assessments?provisional=true", "t3", method="POST",
             form={"rubric_assessment[user_id]": str(s["s1"]), "rubric_assessment[assessment_type]": "grading",
                   "rubric_assessment[criterion_crit_1][points]": "10"}, write=True, rows=pg_rows),
        Case("sg_c ra final without non-final pg", f"/courses/{c_mod}/rubric_associations/{ra}/assessments?provisional=true&final=true", "t1", method="POST",
             form={"rubric_assessment[user_id]": str(s["s2"]), "rubric_assessment[assessment_type]": "grading",
                   "rubric_assessment[criterion_crit_1][points]": "10"}, write=True, rows=pg_rows),
        Case("sg_c bulk_select missing selection", f"/api/v1/courses/{c_mod}/assignments/{a_mod}/provisional_grades/bulk_select", "t1", method="PUT",
             json_body={"provisional_grade_ids": [s["pg_s1"]]}, write=True),
        Case("sg_c mod_set invalid page=0", f"/api/v1/courses/{c_mod}/assignments/{a_mod}/moderated_students?page=0", "t1"),
    ]


def gb_wave_d(s):
    c = s["course"]
    c_lp = s["c_lp"]
    return [
        Case("gb_d history days non-utc", f"/api/v1/courses/{c}/gradebook_history/days", "teacher"),
        Case("gb_d history day details non-utc", f"/api/v1/courses/{c}/gradebook_history/2026-05-03", "teacher"),
        Case("gb_d history invalid date", f"/api/v1/courses/{c}/gradebook_history/not-a-date", "teacher"),
        Case("gb_d history non-numeric grader", f"/api/v1/courses/{c}/gradebook_history/2026-05-03/graders/abc/assignments/{s['asg']}/submissions", "teacher"),
        Case("gb_d custom col non-scalar content", f"/api/v1/courses/{c}/custom_gradebook_columns/{s['col']}/data/{s['s1']}", "teacher",
             method="PUT", json_body={"column_data": {"content": ["nested"]}}, write=True),
        Case("gb_d custom col bulk missing col_id", f"/api/v1/courses/{c}/custom_gradebook_column_data", "teacher",
             method="PUT", json_body={"column_data": [{"user_id": s["s1"], "content": "x"}]}, write=True),
        Case("gb_d overrides non-array", f"/api/v1/courses/{c}/update_final_grade_overrides", "teacher",
             method="PUT", json_body={"override_scores": "not-an-array"}, write=True),
        Case("gb_d grading_rubrics paginated", f"/courses/{c}/grading_rubrics?context_code=course_{c}&page=1&per_page=1", "teacher"),
        Case("gb_d save_assignment_order missing", f"/courses/{c}/save_assignment_order", "teacher", method="POST", write=True),
        Case("gb_d col size numeric", f"/courses/{c}/gradebook/change_gradebook_column_size", "teacher",
             method="POST", json_body={"column_id": "student", "column_size": 180}, write=True),
        Case("gb_d late_policy bad pct + interval", f"/api/v1/courses/{c_lp}/late_policy", "teacher",
             method="POST", json_body={"late_policy": {"late_submission_deduction": "150.5", "late_submission_interval": "week"}}, write=True),
        Case("gb_d show_submissions_upload anon", f"/courses/{c}/gradebook/submissions_upload/{s['asg_anon']}", "teacher", accept=HTML),
    ]


def e1_wave(s):
    c = s["course"]
    sub_rows = "SELECT id, assignment_id, user_id, score, grade, points_deducted, workflow_state FROM submissions ORDER BY id"
    return [
        Case("e1 audit_events text/plain", f"/courses/{c}/assignments/{s['asg']}/submissions/{s['sub_s1']}/audit_events", "admin", accept="text/plain"),
        Case("e1 rubric_assessments read_state missing sub", f"/api/v1/courses/{c}/assignments/{s['asg']}/submissions/{s['s2']}/rubric_assessments/read", "s2"),
        Case("e1 rubric_assessments mark_read missing sub", f"/api/v1/courses/{c}/assignments/{s['asg']}/submissions/{s['s2']}/rubric_assessments/read", "s2", method="PUT", write=True),
        Case("e1 mark_item_read missing sub", f"/api/v1/courses/{c}/assignments/{s['asg']}/submissions/{s['s2']}/read/grade", "s2", method="PUT", write=True),
        Case("e1 clear_unread no cp_count", f"/api/v1/courses/{c}/submissions/{s['s1']}/clear_unread", "admin", method="PUT", write=True),
        Case("e1 pr allocate gmt locked", f"/api/v1/courses/{c}/assignments/{s['asg_locked']}/allocate", "s2", method="POST", write=True),
        Case("e1 pr allocate missing assessor sub", f"/api/v1/courses/{c}/assignments/{s['asg_pr_nosub']}/allocate", "s2", method="POST", write=True),
        Case("e1 pending comment intent", "/files/pending", "s1", method="POST",
             form={"attachment[context_code]": f"course_{c}", "attachment[asset_string]": f"assignment_{s['asg']}",
                   "attachment[intent]": "comment", "attachment[filename]": "c.txt", "attachment[size]": "5"}, write=True),
        Case("e1 pending group submit", "/files/pending", "s1", method="POST",
             form={"attachment[context_code]": f"course_{c}", "attachment[asset_string]": f"assignment_{s['asg_grp']}",
                   "attachment[intent]": "submit", "attachment[filename]": "g.txt", "attachment[size]": "5"}, write=True),
        Case("e1 pending group discussion", "/files/pending", "s1", method="POST",
             form={"attachment[context_code]": f"group_{s['grp']}",
                   "attachment[intent]": "attach_discussion_file", "attachment[filename]": "d.txt", "attachment[size]": "5"}, write=True),
        Case("e1 pending message intent", "/files/pending", "s1", method="POST",
             form={"attachment[context_code]": f"user_{s['s1']}",
                   "attachment[intent]": "message", "attachment[filename]": "m.txt", "attachment[size]": "5"}, write=True),
        Case("e1 create web locked", f"/courses/{c}/assignments/{s['asg_locked']}/submissions", "s1", method="POST", accept=HTML,
             form={"submission[submission_type]": "online_text_entry", "submission[body]": "hi"}, write=True),
        Case("e1 create web blank text", f"/courses/{c}/assignments/{s['asg']}/submissions", "s1", method="POST", accept=HTML,
             form={"submission[submission_type]": "online_text_entry", "submission[body]": "   "}, write=True),
        Case("e1 create web unpub", f"/courses/{c}/assignments/{s['asg_unpub']}/submissions", "teacher", method="POST", accept=HTML,
             form={"submission[submission_type]": "online_text_entry", "submission[body]": "hi"}, write=True),
        Case("e1 create web bad type", f"/courses/{c}/assignments/{s['asg']}/submissions", "s1", method="POST", accept=HTML,
             form={"submission[submission_type]": "online_url", "submission[url]": "https://example.com"}, write=True),
        Case("e1 create web missing media", f"/courses/{c}/assignments/{s['asg_media']}/submissions", "s1", method="POST", accept=HTML,
             form={"submission[submission_type]": "media_recording"}, write=True),
        Case("e1 create web missing annotatable", f"/courses/{c}/assignments/{s['asg_media']}/submissions", "s1", method="POST", accept=HTML,
             form={"submission[submission_type]": "student_annotation"}, write=True),
        Case("e1 late_policy create applicator", f"/api/v1/courses/{c}/late_policy", "teacher", method="POST",
             json_body={"late_policy": {"late_submission_deduction_enabled": True, "late_submission_deduction": 10,
                                        "late_submission_interval": "day", "missing_submission_deduction_enabled": True,
                                        "missing_submission_deduction": 50}}, write=True, rows=sub_rows),
    ]


def e2_wave(s):
    c = s["course"]
    return [
        Case("e2 show entered_grade penalty + prof", f"/courses/{c}/assignments/{s['asg']}/submissions/{s['s1']}", "t1", accept=HTML),
        Case("e2 anon show missing sub", f"/courses/{c}/assignments/{s['asg_mod']}/anonymous_submissions/no_such_anon", "t1", accept=HTML),
        Case("e2 anon preview missing sub", f"/courses/{c}/assignments/{s['asg_mod']}/anonymous_submissions/no_such_anon?preview=1", "t1", accept=HTML),
        Case("e2 preview unauth anon_students", f"/courses/{c}/assignments/{s['asg_mod']}/submissions/{s['s1']}?preview=1", "t1", accept=HTML),
        Case("e2 preview unauth outsider", f"/courses/{c}/assignments/{s['asg']}/submissions/{s['s1']}?preview=1", "outsider", accept=HTML),
        Case("e2 download empty", f"/courses/{c}/assignments/{s['asg']}/submissions/{s['s1']}?download=", "t1", accept=HTML),
        Case("e2 download missing asg", f"/courses/{c}/assignments/999999/submissions/{s['s1']}?download=1", "t1", accept=HTML),
        Case("e2 download unauth", f"/courses/{c}/assignments/{s['asg']}/submissions/{s['s1']}?download=1", "outsider", accept=HTML),
        Case("e2 anon download missing sub", f"/courses/{c}/assignments/{s['asg_mod']}/anonymous_submissions/no_such_anon?download=1", "t1", accept=HTML),
        Case("e2 for_students bookmarked per_page=1", f"/api/v1/courses/{c}/students/submissions?student_ids[]=all&per_page=1", "t1"),
        Case("e2 for_students bookmarked invalid page=2", f"/api/v1/courses/{c}/students/submissions?student_ids[]=all&page=2", "t1"),
        Case("e2 update_sub html redirect", f"/courses/{c}/gradebook/update_submission", "t1", method="POST", accept=HTML,
             form={"submission[assignment_id]": str(s["asg"]), "submission[user_id]": str(s["s1"]), "submission[grade]": "85"}, write=True),
        Case("e2 update_sub anon_id unknown", f"/courses/{c}/gradebook/update_submission.json", "t1", method="POST",
             json_body={"submission": {"assignment_id": s["asg_mod"], "anonymous_id": "bogus", "grade": "7"}}, write=True),
        Case("e2 update_sub provisional max graders", f"/courses/{c}/gradebook/update_submission.json", "t2", method="POST",
             json_body={"submission": {"assignment_id": s["asg_mod"], "user_id": s["s1"], "grade": "7", "provisional": True}}, write=True),
        Case("e2 update_sub provisional final no pg", f"/courses/{c}/gradebook/update_submission.json", "t1", method="POST",
             json_body={"submission": {"assignment_id": s["asg_mod"], "user_id": s["s2"], "grade": "7", "provisional": True, "final": True}}, write=True),
    ]


def e3_wave(s):
    c = s["course"]
    sub_rows = "SELECT id, assignment_id, user_id, score, grade, workflow_state FROM submissions ORDER BY id"
    cmt_rows = "SELECT id, submission_id, author_id, comment FROM submission_comments ORDER BY id"
    return [
        Case("e3 turnitin_report teacher", f"/courses/{c}/assignments/{s['asg']}/submissions/{s['s1']}/turnitin/attachment_{s['att']}", "t1", accept=HTML),
        Case("e3 turnitin_report student", f"/courses/{c}/assignments/{s['asg']}/submissions/{s['s1']}/turnitin/attachment_{s['att']}", "s1", accept=HTML),
        Case("e3 comments_pdf unknown page_size", f"/submissions/{s['sub1']}/comments?page_size=BOGUS", "t1", accept="application/pdf"),
        Case("e3 comments_pdf html wrapped", f"/submissions/{s['sub1']}/comments", "t1", accept="application/pdf"),
        Case("e3 grade_summary legacy rubric + att + tii", f"/courses/{c}/grades/{s['s1']}", "t1", accept=HTML),
        Case("e3 ra create group assignment", f"/courses/{c}/rubric_associations/{s['ra_grp']}/assessments", "t1", method="POST",
             form={"rubric_assessment[user_id]": str(s["s1"]), "rubric_assessment[assessment_type]": "grading",
                   "rubric_assessment[criterion_crit_1][points]": "18"}, write=True, rows=sub_rows),
        Case("e3 ra create graded_anonymously", f"/courses/{c}/rubric_associations/{s['ra_assoc']}/assessments", "t1", method="POST",
             form={"rubric_assessment[user_id]": str(s["s2"]), "rubric_assessment[assessment_type]": "grading",
                   "graded_anonymously": "true", "rubric_assessment[criterion_crit_1][points]": "85"}, write=True, rows=sub_rows),
        Case("e3 publish provisional with late_policy", f"/api/v1/courses/{c}/assignments/{s['asg_mod']}/provisional_grades/publish", "t1", method="POST",
             write=True, rows=sub_rows),
        Case("e3 api update provisional non-mod", f"/api/v1/courses/{c}/assignments/{s['asg']}/submissions/{s['s2']}", "t1", method="PUT",
             json_body={"submission": {"posted_grade": "80"}, "provisional": True}, write=True, rows=sub_rows),
        Case("e3 api update mod unpublished", f"/api/v1/courses/{c}/assignments/{s['asg_mod']}/submissions/{s['s2']}", "t1", method="PUT",
             json_body={"submission": {"posted_grade": "8"}}, write=True, rows=sub_rows),
        Case("e3 api update html comment", f"/api/v1/courses/{c}/assignments/{s['asg']}/submissions/{s['s2']}", "t1", method="PUT",
             json_body={"comment": {"text_comment": "<b>Great</b> job!"}}, write=True, rows=cmt_rows),
        Case("e3 web comment html", f"/courses/{c}/assignments/{s['asg']}/submissions/{s['s2']}.json", "t1", method="PUT",
             form={"submission[comment]": "<b>Nice</b>"}, write=True, rows=cmt_rows),
        Case("e3 web comment group", f"/courses/{c}/assignments/{s['asg_grp']}/submissions/{s['s1']}.json", "t1", method="PUT",
             form={"submission[comment]": "team note", "submission[group_comment]": "true"}, write=True, rows=cmt_rows),
        Case("e3 web comment student self", f"/courses/{c}/assignments/{s['asg']}/submissions/{s['s1']}.json", "s1", method="PUT",
             form={"submission[comment]": "my note"}, write=True, rows=cmt_rows),
        Case("e3 update_sub with comment", f"/courses/{c}/gradebook/update_submission.json", "t1", method="POST",
             json_body={"submission": {"assignment_id": s["asg"], "user_id": s["s2"], "grade": "77", "comment": "solid"}}, write=True, rows=cmt_rows),
        Case("e3 update_sub graded_anonymously", f"/courses/{c}/gradebook/update_submission.json", "t1", method="POST",
             json_body={"submission": {"assignment_id": s["asg"], "user_id": s["s2"], "grade": "78", "graded_anonymously": True}}, write=True, rows=sub_rows),
    ]


SETS = {
    "what_if": what_if,
    "docviewer": docviewer,
    "notify_send": notify_send,
    "gb_brief": gb_brief,
    "zip_sender": zip_sender,
    "sg_overrides": sg_overrides,
    "orphan_comment": orphan_comment,
    "plagiarism_brief": plagiarism_brief,
    "sg_wave_c": sg_wave_c,
    "gb_wave_d": gb_wave_d,
    "e1_wave": e1_wave,
    "e2_wave": e2_wave,
    "e3_wave": e3_wave,
}
