"""Dashboard: GetDashboardCards, GetDashboardActivityStreamSummary (both
dashcard_query_enabled variants), GetUserCoursesWithGradesConnection."""
CASES = []
who = [("teacher", S["teacher_pid"], S["teacher_id"]), ("student", S["student_pid"], S["student_id"]),
       ("student2", S["student2_pid"], S["student2_id"]), ("observer", S["observer_pid"], S["observer_id"]),
       ("invitee", S["invitee_pid"], S["invitee_id"]), ("admin", S["admin_pid"], S["admin_id"])]
for v in ("true", "false"):
    dc = UI("GetDashboardCards", "plain", f"[dashcard_query_enabled={v}]")
    sm = UI("GetDashboardActivityStreamSummary", "plain", f"[dashcard_query_enabled={v}]")
    for w, pid, uid in who:
        CASES.append((f"cards-{v}-{w}", dc, {"userID": str(uid)}, pid))
        CASES.append((f"summary-{v}-{w}", sm, {"userID": str(uid)}, pid))
    CASES += [(f"cards-{v}-other", dc, {"userID": str(S["student_id"])}, S["teacher_pid"]),
              (f"cards-{v}-anon", dc, {"userID": str(S["student_id"])}, None),
              (f"cards-{v}-observee", dc, {"userID": str(S["observer_id"]), "observedUserID": str(S["student_id"])}, S["observer_pid"]),
              (f"cards-{v}-observee-missing", dc, {"userID": str(S["observer_id"]), "observedUserID": "999999"}, S["observer_pid"]),
              (f"cards-{v}-missing", dc, {"userID": "999999"}, S["teacher_pid"]),
              (f"summary-{v}-other", sm, {"userID": str(S["student_id"])}, S["teacher_pid"]),
              (f"summary-{v}-anon", sm, {"userID": str(S["student_id"])}, None)]
dc = UI("GetDashboardCards", "plain", "[dashcard_query_enabled=true]")
sm = UI("GetDashboardActivityStreamSummary", "plain", "[dashcard_query_enabled=true]")
CASES += [
    ("cards-tabs-hidden", dc, {"userID": str(S["teacher_id"])}, S["teacher_pid"], "w",
     f"UPDATE courses SET tab_configuration = E'---\\n- id: 14\\n  hidden: true\\n- id: 13\\n' WHERE id = {S['course']};"),
    ("cards-k5", dc, {"userID": str(S["student_id"])}, S["student_pid"], "w",
     f"UPDATE accounts SET settings = E'---\\n:enable_as_k5_account:\\n  :value: true\\n' WHERE id = {S['root']};"),
    ("cards-image", dc, {"userID": str(S["student_id"])}, S["student_pid"], "w",
     f"UPDATE courses SET settings = E'---\\n:image_url: http://example.com/i.png\\n' WHERE id = {S['course']};"),
    ("summary-read", sm, {"userID": str(S["student_id"])}, S["student_pid"], "w",
     f"UPDATE stream_item_instances SET workflow_state = 'read' WHERE id IN (SELECT min(id) FROM stream_item_instances WHERE user_id = {S['student_id']});"),
]
for v in ("true", "false"):
    for f in ("plain",):
        pass
for f in ("plain", "apollo"):
    uc = UI("GetUserCoursesWithGradesConnection", f)
    for w, pid, uid in who:
        CASES.append((f"ucg-{f}-{w}", uc, {"userId": str(uid)}, pid))
    CASES += [(f"ucg-{f}-first1", uc, {"userId": str(S["student_id"]), "first": 1}, S["student_pid"]),
              (f"ucg-{f}-after", uc, {"userId": str(S["student_id"]), "first": 1, "after": "MQ"}, S["student_pid"]),
              (f"ucg-{f}-other", uc, {"userId": str(S["student_id"])}, S["teacher_pid"]),
              (f"ucg-{f}-anon", uc, {"userId": str(S["student_id"])}, None),
              (f"ucg-{f}-missing", uc, {"userId": "999999"}, S["teacher_pid"])]
uc = UI("GetUserCoursesWithGradesConnection", "plain")
CASES += [("ucg-override", uc, {"userId": str(S["student_id"])}, S["student_pid"], "w",
           f"UPDATE scores SET override_score = 91.5 WHERE enrollment_id IN (SELECT id FROM enrollments WHERE user_id = {S['student_id']}) AND course_score;"),
          ("ucg-no-standard", uc, {"userId": str(S["student2_id"])}, S["student2_pid"], "w",
           f"UPDATE courses SET grading_standard_id = NULL WHERE id = {S['course']};")]

for _k in ["GetDashboardCards:plain:[dashcard_query_enabled=true]", "GetDashboardCards:plain:[dashcard_query_enabled=false]",
           "GetDashboardActivityStreamSummary:plain:[dashcard_query_enabled=true]",
           "GetDashboardActivityStreamSummary:plain:[dashcard_query_enabled=false]",
           "GetUserCoursesWithGradesConnection:plain", "GetUserCoursesWithGradesConnection:apollo"]:
    _p = _k.split(":", 2)
    CASES.append((f"empty-{_k}", UI(*_p), {}, S["teacher_pid"]))
