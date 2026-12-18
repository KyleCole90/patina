"""Assignment pages: module sequence, student and teacher assignment reads
and writes."""
import base64
CASES = []
rel = lambda t, i: base64.b64encode(f"{t}-{i}".encode()).decode()
t, st, out = S["teacher_pid"], S["student_pid"], S["outsider_pid"]
m1, m2, m3 = S["module_items"]
seq = UI("GetModuleSequence", "apollo")
for w, pid in [("teacher", t), ("student", st), ("outsider", out), ("anon", None)]:
    for i, mi in enumerate((m1, m2, m3)):
        CASES.append((f"seq-{w}-{i}", seq, {"moduleItemId": str(mi)}, pid))
CASES += [
    ("seq-relay", seq, {"moduleItemId": rel("ModuleItem", m2)}, t),
    ("seq-wrong-type", seq, {"moduleItemId": rel("User", m2)}, t),
    ("seq-missing", seq, {"moduleItemId": "999999"}, t),
    ("seq-unpublished-student", seq, {"moduleItemId": str(m1)}, st, "w",
     f"UPDATE content_tags SET workflow_state = 'unpublished' WHERE id = {m2};"),
    ("seq-unpublished-teacher", seq, {"moduleItemId": str(m1)}, t, "w",
     f"UPDATE content_tags SET workflow_state = 'unpublished' WHERE id = {m2};"),
    ("seq-subheader", seq, {"moduleItemId": str(m1)}, t, "w",
     f"UPDATE content_tags SET content_type = 'ContextModuleSubHeader' WHERE id = {m2};"),
    ("seq-deleted", seq, {"moduleItemId": str(m2)}, t, "w",
     f"UPDATE content_tags SET workflow_state = 'deleted' WHERE id = {m2};"),
]
lo = UI("GetStudentAssignmentLoggedOut", "apollo")
A = str(S["assignment"])
PUB = f"UPDATE courses SET is_public = true WHERE id = {S['course']};"
for w, pid in [("teacher", t), ("student", st), ("outsider", out), ("anon", None)]:
    CASES.append((f"lo-{w}", lo, {"assignmentLid": A}, pid))
    CASES.append((f"lo-public-{w}", lo, {"assignmentLid": A}, pid, "w", PUB))
CASES += [
    ("lo-public-b", lo, {"assignmentLid": str(S["assignment2"])}, None, "w", PUB),
    ("lo-public-unpublished", lo, {"assignmentLid": str(S["assignment3"])}, None, "w", PUB),
    ("lo-relay", lo, {"assignmentLid": rel("Assignment", A)}, st),
    ("lo-wrong-type", lo, {"assignmentLid": rel("User", A)}, st),
    ("lo-garbage", lo, {"assignmentLid": "x!"}, st),
    ("lo-missing", lo, {"assignmentLid": "999999"}, st),
]
fe = UI("GetAssignmentForEdit", "apollo")
for w, pid in [("teacher", t), ("student", st), ("outsider", out), ("anon", None)]:
    CASES.append((f"edit-{w}", fe, {"assignmentLid": A}, pid))
CASES += [
    ("edit-unsubmitted", fe, {"assignmentLid": str(S["assignment2"])}, t),
    ("edit-unpublished", fe, {"assignmentLid": str(S["assignment3"])}, t),
    ("edit-relay", fe, {"assignmentLid": rel("Assignment", A)}, t),
    ("edit-garbage", fe, {"assignmentLid": "x!"}, t),
    ("edit-missing", fe, {"assignmentLid": "999999"}, t),
    ("edit-no-user-sub", fe, {"assignmentLid": A}, t, "w",
     f"UPDATE submissions SET submission_type = NULL WHERE assignment_id = {A};"),
]
sa = UI("GetAssignmentRubricSelfAssessmentSettings", "plain")
ra = UI("GetAssignmentRubricAssessments", "plain")
for w, pid in [("teacher", t), ("student", st), ("outsider", out), ("anon", None)]:
    CASES.append((f"self-{w}", sa, {"assignmentId": A}, pid))
    CASES.append((f"ra-{w}", ra, {"assignmentId": A}, pid))
A2 = str(S["assignment2"])
CASES += [
    ("self-no-rubric", sa, {"assignmentId": A2}, t),
    ("ra-no-rubric", ra, {"assignmentId": A2}, t),
    ("self-enabled", sa, {"assignmentId": A}, t, "w", f"UPDATE assignments SET rubric_self_assessment_enabled = true WHERE id = {A};"),
    ("self-past-due", sa, {"assignmentId": A}, t, "w", f"UPDATE submissions SET cached_due_date = '2026-12-01' WHERE assignment_id = {A};"),
    ("self-future-due", sa, {"assignmentId": A}, t, "w", f"UPDATE submissions SET cached_due_date = '2027-01-01' WHERE assignment_id = {A};"),
    ("self-group", sa, {"assignmentId": A}, t, "w", f"UPDATE assignments SET group_category_id = {S['group_category']} WHERE id = {A};"),
    ("self-has-self", sa, {"assignmentId": A}, t, "w", "UPDATE rubric_assessments SET assessment_type = 'self_assessment';"),
    ("self-assoc-deleted", sa, {"assignmentId": A}, t, "w", f"UPDATE rubric_associations SET workflow_state = 'deleted' WHERE id = {S['rubric_association']};"),
    ("ra-garbage", ra, {"assignmentId": "x!"}, t),
    ("ra-missing", ra, {"assignmentId": "999999"}, t),
    ("ra-concluded", ra, {"assignmentId": A}, t, "w", f"UPDATE enrollments SET workflow_state = 'completed' WHERE user_id = {S['student_id']};"),
    ("ra-inactive", ra, {"assignmentId": A}, t, "w", f"UPDATE enrollments SET workflow_state = 'inactive' WHERE user_id = {S['student_id']};"),
]
fc = UI("GetSubmissionForComments", "apollo")
SU, S2 = str(S["student_id"]), str(S["student2_id"])
CASES += [
    ("fc-teacher", fc, {"assignmentId": A, "userId": SU}, t),
    ("fc-teacher-s2", fc, {"assignmentId": A, "userId": S2}, t),
    ("fc-student", fc, {"assignmentId": A, "userId": SU}, st),
    ("fc-student-other", fc, {"assignmentId": A, "userId": S2}, st),
    ("fc-outsider", fc, {"assignmentId": A, "userId": SU}, out),
    ("fc-anon", fc, {"assignmentId": A, "userId": SU}, None),
    ("fc-relay-user", fc, {"assignmentId": A, "userId": rel("User", SU)}, t),
    ("fc-garbage-user", fc, {"assignmentId": A, "userId": "x!"}, t),
    ("fc-relay", fc, {"assignmentId": rel("Assignment", A), "userId": SU}, t),
    ("fc-missing", fc, {"assignmentId": "999999", "userId": SU}, t),
    ("fc-graded-topic", fc, {"assignmentId": str(S["graded_assignment"]), "userId": SU}, t),
    ("fc-excused", fc, {"assignmentId": A, "userId": SU}, t, "w", f"UPDATE submissions SET excused = true WHERE assignment_id = {A};"),
    ("fc-resubmitted", fc, {"assignmentId": A, "userId": SU}, t, "w", f"UPDATE submissions SET grade_matches_current_submission = false WHERE assignment_id = {A};"),
    ("fc-group", fc, {"assignmentId": A, "userId": SU}, t, "w", f"UPDATE assignments SET group_category_id = {S['group_category']}, grade_group_students_individually = true, submission_types = 'on_paper' WHERE id = {A};"),
]
C = str(S["course"])
for form in ("plain", "apollo"):
    for name in ("GetCourseAssignmentGroups", "GetCourseModulesDeprecated"):
        d = UI(name, form)
        for w, pid in [("teacher", t), ("student", st), ("outsider", out), ("anon", None)]:
            CASES.append((f"{name}-{form}-{w}", d, {"courseId": C}, pid))
        CASES += [
            (f"{name}-{form}-cursor", d, {"courseId": C, "cursor": "MQ"}, t),
            (f"{name}-{form}-relay", d, {"courseId": rel("Course", C)}, t),
            (f"{name}-{form}-garbage", d, {"courseId": "x!"}, t),
            (f"{name}-{form}-missing", d, {"courseId": "999999"}, t),
        ]
CASES += [
    ("modules-unpublished-student", UI("GetCourseModulesDeprecated", "plain"), {"courseId": C}, st, "w",
     f"UPDATE context_modules SET workflow_state = 'unpublished' WHERE id = {S['module']};"),
    ("groups-deleted", UI("GetCourseAssignmentGroups", "plain"), {"courseId": C}, t, "w",
     f"UPDATE assignment_groups SET workflow_state = 'deleted' WHERE id = {S['assignment_group2']};"),
]
# the two-server gate's shape: no postCommentsAt/postGradesAt, `postPolicy._id`
PP = """
mutation SetAssignmentPostPolicy($assignmentId: ID!, $postManually: Boolean!) {
  setAssignmentPostPolicy(input: {assignmentId: $assignmentId, postManually: $postManually}) {
    postPolicy { _id postManually }
    errors { attribute message }
  }
}
"""
CASES += [
    ("pp-manual", PP, {"assignmentId": A, "postManually": True}, t, "w"),
    ("pp-auto", PP, {"assignmentId": A, "postManually": False}, t, "w"),
    ("pp-student", PP, {"assignmentId": A, "postManually": True}, st, "w"),
]

# empty variables: Rails' variable errors (the cp29 sweep's replay)
for _k in ['GetAssignmentForEdit:apollo', 'GetAssignmentRubricAssessments:plain', 'GetAssignmentRubricSelfAssessmentSettings:plain', 'GetCourseAssignmentGroups:apollo', 'GetCourseAssignmentGroups:plain', 'GetCourseModulesDeprecated:apollo', 'GetCourseModulesDeprecated:plain', 'GetModuleSequence:apollo', 'GetStudentAssignmentLoggedOut:apollo', 'GetSubmissionForComments:apollo']:
    _p = _k.split(':', 2)
    CASES.append((f"empty-{_k}", UI(*_p), {}, S["teacher_pid"], "w"))
