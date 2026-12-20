"""Edge cases for argument coercion and submission statistics (seed C)."""
exec(open(__file__.replace("w33/conditions.py", "w31/b_common.py")).read())
CASES = []
C = S["course"]


def probe(label, field, pid=T, sql=""):
    CASES.append((label, f'{{ c:course(id:"{C}") {{ result:{field} }} }}', {}, pid, "w", sql))


for name, args in [
    ("numeric", f'userIds:[{S["student_id"]}]'),
    ("bad", 'userIds:["x!"]'),
    ("wrong", f'userIds:["{rel("Course", C)}"]'),
    ("null", "filter:null"),
    ("sort-null", "sort:null"),
    ("empty", "filter:{enrollmentStates:[]}"),
    ("filter-overrides", f'userIds:["9999"],filter:{{userIds:["{S["student_id"]}"]}}'),
]:
    probe(name, f"usersConnection({args}) {{ nodes {{ _id }} }}")
probe("file-denied", f'filesConnection(filter:{{userId:"{S["teacher_id"]}"}}) {{ nodes {{ _id }} }}', ST)
probe("file-null", 'filesConnection(filter:null) { nodes { _id } }')
probe("updated-date", 'submissionsConnection(filter:{updatedSince:"2100-01-01"}) { nodes { _id } }')
probe("updated-invalid", 'submissionsConnection(filter:{updatedSince:"yesterday"}) { nodes { _id } }')
for state in ["unsubmitted", "pending_review", "submitted", "graded"]:
    probe(f"stats-{state}", """submissionStatistics {
        submissionsDueThisWeekCount submissionsDueCount submittedSubmissionsCount
        submittedAndGradedCount submittedNotGradedCount submissionsSubmittedCount
        future:submissionsDueCount(startDate:"2099-01-01T00:00:00Z",endDate:"2100-01-01T00:00:00Z")
    }""", ST, f"""UPDATE submissions SET workflow_state='{state}', cached_due_date='2026-12-13',
                  late_policy_status=NULL, score=NULL, excused=false WHERE user_id={S['student_id']};""")
