"""Direct share: CourseAndModulePicker_AssignmentsByCourseIdQuery (plain and apollo)."""
import base64
CASES = []
C = str(S["course"])
rel = lambda t, i: base64.b64encode(f"{t}-{i}".encode()).decode()
who = [("teacher", S["teacher_pid"]), ("student", S["student_pid"]), ("student2", S["student2_pid"]),
       ("outsider", S["outsider_pid"]), ("admin", S["admin_pid"]), ("anon", None)]
GP = (f"INSERT INTO grading_period_groups (course_id, workflow_state, created_at, updated_at, root_account_id) "
      f"VALUES ({C}, 'active', now(), now(), {S['root']}); "
      f"INSERT INTO grading_periods (title, start_date, end_date, close_date, grading_period_group_id, workflow_state, created_at, updated_at, root_account_id) "
      f"SELECT 'gp', '2026-12-01', '2026-12-31', '2026-12-31', id, 'active', now(), now(), {S['root']} FROM grading_period_groups WHERE course_id = {C};")
for form in ("plain", "apollo"):
    d = UI("CourseAndModulePicker_AssignmentsByCourseIdQuery", form)
    for w, pid in who:
        CASES.append((f"{form}-{w}", d, {"courseId": C}, pid))
    t = S["teacher_pid"]
    CASES += [
        (f"{form}-relay", d, {"courseId": rel("Course", C)}, t),
        (f"{form}-wrong-type", d, {"courseId": rel("User", C)}, t),
        (f"{form}-garbage", d, {"courseId": "x!"}, t),
        (f"{form}-missing", d, {"courseId": "999999"}, t),
    ]
d = UI("CourseAndModulePicker_AssignmentsByCourseIdQuery", "plain")
t, st = S["teacher_pid"], S["student_pid"]
CASES += [
    ("assoc-deleted", d, {"courseId": C}, t, "w",
     f"UPDATE rubric_associations SET workflow_state = 'deleted' WHERE id = {S['rubric_association']};"),
    ("assoc-older-deleted", d, {"courseId": C}, t, "w",
     f"INSERT INTO rubric_associations (rubric_id, association_id, association_type, context_id, context_type, purpose, workflow_state, created_at, updated_at, root_account_id) "
     f"VALUES ({S['rubric']}, {S['assignment2']}, 'Assignment', {C}, 'Course', 'grading', 'deleted', '2020-01-01', now(), {S['root']}), "
     f"({S['rubric']}, {S['assignment2']}, 'Assignment', {C}, 'Course', 'grading', 'active', '2021-01-01', now(), {S['root']});"),
    ("da-student", d, {"courseId": C}, st, "w",
     f"UPDATE assignments SET only_visible_to_overrides = true WHERE id = {S['assignment2']};"),
    ("da-teacher", d, {"courseId": C}, t, "w",
     f"UPDATE assignments SET only_visible_to_overrides = true WHERE id = {S['assignment2']};"),
    ("deleted-assignment", d, {"courseId": C}, t, "w",
     f"UPDATE assignments SET workflow_state = 'deleted' WHERE id = {S['assignment2']};"),
    ("gp-none", d, {"courseId": C}, t, "w", GP),
    ("gp-sub", d, {"courseId": C}, t, "w",
     GP + f" UPDATE submissions SET grading_period_id = (SELECT max(id) FROM grading_periods) WHERE assignment_id = {S['assignment']};"),
]

# empty variables: Rails' variable errors (the cp29 sweep's replay)
for _k in ['CourseAndModulePicker_AssignmentsByCourseIdQuery:apollo', 'CourseAndModulePicker_AssignmentsByCourseIdQuery:plain']:
    _p = _k.split(':', 2)
    CASES.append((f"empty-{_k}", UI(*_p), {}, S["teacher_pid"], "w"))
