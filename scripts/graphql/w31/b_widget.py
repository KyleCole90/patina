"""audit-b widget dashboard: course work, grades, stats, layout writes.

graphql-audit-a owns its notifications, announcements, conversations and
instructors documents."""
exec(open(__file__.replace("b_widget.py", "b_common.py")).read())
CASES = []
C, s1 = str(S["course"]), str(S["student_id"])
who = [("student", ST), ("observer", S["observer_pid"]), ("teacher", T), ("admin", AD), ("anon", None)]
def me(pid):
    return {ST: s1, S["observer_pid"]: str(S["observer_id"]), T: str(S["teacher_id"]), AD: str(S["admin_id"])}.get(pid, s1)
reads = [
    ("course-work", "GetUserCourseWork", {"first": 10}),
    ("course-work-filter", "GetUserCourseWork", {"first": 2, "courseFilter": C, "startDate": "2026-12-01T00:00:00Z", "endDate": "2026-12-31T00:00:00Z"}),
    ("course-work-last", "GetUserCourseWork", {"last": 2, "before": "MQ"}),
    ("course-stats", "GetUserCourseStatistics", {"startDate": "2026-12-01T00:00:00Z", "endDate": "2026-12-31T00:00:00Z"}),
    ("course-stats-baddate", "GetUserCourseStatistics", {"startDate": "nope", "endDate": "2026-12-31T00:00:00Z"}),
    ("recent-grades", "GetRecentGrades", {"first": 5}),
    ("recent-grades-filter", "GetRecentGrades", {"first": 5, "courseFilter": C}),
]
for label, n, v in reads:
    for f, d in forms(n):
        for w, pid in who:
            CASES.append((f"{label}-{f}-{w}", d, {"userId": me(pid), **v}, pid))
        CASES.append((f"{label}-{f}-other-user", d, {"userId": str(S["student2_id"]), **v}, ST))
        CASES.append((f"{label}-{f}-observed", d, {"userId": str(S["observer_id"]), "observedUserId": s1, **v}, S["observer_pid"]))
for f, d in forms("GetSubmissionDetails"):
    CASES += sweep(f"submission-details-{f}", d, {"submissionId": str(S["submission"])})
m = lambda n: UI(n)
writes = [
    ("tab", m("UpdateLearnerDashboardTabSelection"), {"tab": "courses"}),
    ("tab-bad", m("UpdateLearnerDashboardTabSelection"), {"tab": "nope"}),
    ("config", m("UpdateWidgetDashboardConfig"), {"widgetId": "w1", "filters": {"a": 1}}),
    ("layout", m("UpdateWidgetDashboardLayout"), {"layout": "{\"columns\":[]}"}),
    ("layout-bad", m("UpdateWidgetDashboardLayout"), {"layout": "not json"}),
    ("accept-missing", m("AcceptEnrollmentInvitation"), {"enrollmentUuid": "nope"}),
    ("reject-missing", m("RejectEnrollmentInvitation"), {"enrollmentUuid": "nope"}),
]
for label, d, wv in writes:
    for w, pid in [("student", ST), ("teacher", T)]:
        CASES.append((f"{label}-{w}", d, wv, pid, "w"))
CASES += empties(["GetUserCourseWork", "GetRecentGrades", "UpdateWidgetDashboardLayout"])
