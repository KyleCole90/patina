"""Gradebook: GradebookQuery and the four Gradebook__Get* documents."""
import base64
CASES = []
# Rails reads enrollments and submissions unordered: give write cases one heap layout
CLUSTER = ["enrollments", "submissions"]
C = str(S["course"])
rel = lambda t, i: base64.b64encode(f"{t}-{i}".encode()).decode()
who = [("teacher", S["teacher_pid"]), ("student", S["student_pid"]), ("observer", S["observer_pid"]),
       ("outsider", S["outsider_pid"]), ("admin", S["admin_pid"]), ("anon", None)]
t = S["teacher_pid"]
GP = (f"INSERT INTO grading_period_groups (course_id, workflow_state, created_at, updated_at, root_account_id) "
      f"VALUES ({C}, 'active', now(), now(), {S['root']}); "
      f"INSERT INTO grading_periods (title, start_date, end_date, close_date, grading_period_group_id, workflow_state, created_at, updated_at, root_account_id) "
      f"SELECT 'gp', '2026-12-01', '2026-12-31', '2026-12-31', id, 'active', now(), now(), {S['root']} FROM grading_period_groups WHERE course_id = {C};")
GQ = [UI("GradebookQuery", f) for f in ("plain", "apollo")]
for i, d in enumerate(GQ):
    f = ("plain", "apollo")[i]
    for w, pid in who:
        CASES.append((f"gq-{f}-{w}", d, {"courseId": C}, pid))
    CASES += [(f"gq-{f}-relay", d, {"courseId": rel("Course", C)}, t),
              (f"gq-{f}-missing", d, {"courseId": "999999"}, t),
              (f"gq-{f}-course2", d, {"courseId": str(S["course2"])}, t)]
CASES += [
    ("gq-gp", GQ[0], {"courseId": C}, t, "w", GP),
    ("gq-deleted-sub", GQ[0], {"courseId": C}, t, "w",
     f"UPDATE submissions SET workflow_state = 'deleted' WHERE id = {S['submission']};"),
    ("gq-concluded-student", GQ[0], {"courseId": C}, t, "w",
     f"UPDATE enrollments SET workflow_state = 'completed' WHERE user_id = {S['student2_id']} AND course_id = {C};"),
    ("gq-deleted-outcome", GQ[0], {"courseId": C}, t, "w",
     f"UPDATE content_tags SET workflow_state = 'deleted' WHERE content_type = 'LearningOutcome';"),
]

AG = UI("Gradebook__GetAssignmentGroups")
for w, pid in who:
    CASES.append((f"ag-{w}", AG, {"courseId": C}, pid))
CASES += [("ag-after", AG, {"courseId": C, "after": "MQ"}, t), ("ag-after-bad", AG, {"courseId": C, "after": "zz"}, t),
          ("ag-missing", AG, {"courseId": "999999"}, t),
          ("ag-deleted", AG, {"courseId": C}, t, "w",
           f"UPDATE assignment_groups SET workflow_state = 'deleted' WHERE id = {S['assignment_group']};")]

AS = UI("Gradebook__GetAssignments")
for g in ("assignment_group", "assignment_group2"):
    for w, pid in who:
        CASES.append((f"as-{g}-{w}", AS, {"assignmentGroupId": str(S[g])}, pid))
CASES += [("as-relay", AS, {"assignmentGroupId": rel("AssignmentGroup", S["assignment_group"])}, t),
          ("as-gp-null", AS, {"assignmentGroupId": str(S["assignment_group"]), "gradingPeriodId": None}, t),
          ("as-after", AS, {"assignmentGroupId": str(S["assignment_group"]), "after": "MQ"}, t),
          ("as-missing", AS, {"assignmentGroupId": "999999"}, t),
          ("as-gp", AS, {"assignmentGroupId": str(S["assignment_group"]), "gradingPeriodId": "1"}, t, "w", GP),
          ("as-override", AS, {"assignmentGroupId": str(S["assignment_group2"])}, t, "w",
           f"UPDATE assignments SET only_visible_to_overrides = true WHERE id = {S['assignment2']};"
           f"INSERT INTO assignment_overrides (assignment_id, assignment_version, set_type, set_id, title, workflow_state, due_at, due_at_overridden, created_at, updated_at, root_account_id) "
           f"VALUES ({S['assignment2']}, 1, 'CourseSection', {S['section2']}, 'w31 o', 'active', '2026-12-24', true, now(), now(), {S['root']});"),
          ("as-gp-current", AS, {"assignmentGroupId": str(S["assignment_group"])}, t, "w",
           GP + f"UPDATE submissions SET grading_period_id = (SELECT max(id) FROM grading_periods) WHERE assignment_id = {S['assignment']};"),
          ("as-gp-not-current", AS, {"assignmentGroupId": str(S["assignment_group"])}, t, "w",
           GP.replace("'2026-12-01', '2026-12-31', '2026-12-31'", "'2025-01-01', '2025-02-01', '2025-02-01'")),
          ("as-module-rubric", AS, {"assignmentGroupId": str(S["assignment_group"])}, S["student_pid"])]

EN = UI("Gradebook__GetEnrollments")
for w, pid in who:
    CASES.append((f"en-{w}", EN, {"courseId": C}, pid))
CASES += [("en-userids", EN, {"courseId": C, "userIds": [str(S["student2_id"])]}, t),
          ("en-userids-empty", EN, {"courseId": C, "userIds": []}, t),
          ("en-after", EN, {"courseId": C, "after": "Mg"}, t),
          ("en-inactive", EN, {"courseId": C}, t, "w",
           f"UPDATE enrollments SET workflow_state = 'inactive', last_activity_at = '2026-12-10' WHERE user_id = {S['student_id']} AND course_id = {C};"),
          ("en-limited", EN, {"courseId": C}, t, "w",
           f"UPDATE enrollments SET limit_privileges_to_course_section = true, start_at = '2026-11-01', end_at = '2027-01-01' WHERE user_id = {S['student2_id']};")]

US = UI("Gradebook__GetUsers")
for w, pid in who:
    CASES.append((f"us-{w}", US, {"courseId": C, "first": 50}, pid))
CASES += [("us-first1", US, {"courseId": C, "first": 1}, t),
          ("us-after", US, {"courseId": C, "first": 2, "after": "Mg"}, t),
          ("us-userids", US, {"courseId": C, "first": 50, "userIds": [str(S["student_id"])]}, t),
          ("us-avatar", US, {"courseId": C, "first": 50}, t, "w",
           f"UPDATE users SET avatar_image_url = 'http://example.com/a.png', avatar_image_source = 'external' WHERE id = {S['student_id']};"
           f"UPDATE accounts SET settings = settings || E'\\n:enable_profiles: true' WHERE id = {S['root']} AND false;"),
          ("us-group-noncollab", US, {"courseId": C, "first": 50}, t, "w",
           f"UPDATE groups SET non_collaborative = true WHERE id = {S['group']};"),
          ("us-missing", US, {"courseId": "999999", "first": 5}, t)]

# empty variables: Rails' variable errors
for _k in ["GradebookQuery:plain", "GradebookQuery:apollo", "Gradebook__GetAssignmentGroups:plain",
           "Gradebook__GetAssignments:plain", "Gradebook__GetEnrollments:plain", "Gradebook__GetUsers:plain"]:
    _p = _k.split(":", 2)
    CASES.append((f"empty-{_k}", UI(*_p), {}, t))
