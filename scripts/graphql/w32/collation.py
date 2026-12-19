"""Sortable-name order: ICU collation (best_unicode_collation_key), not LOWER()."""
C, Q, t, G = S["course"], S["quiz"], S["teacher_pid"], S["group_category"]
CASES = [
    ("group-unassigned", f"/courses/{C}/group_unassigned_members?category_id={G}", t),
    ("group-unassigned-p2", f"/courses/{C}/group_unassigned_members?category_id={G}&per_page=3&page=2", t),
    ("quiz-submission-users", f"/api/v1/courses/{C}/quizzes/{Q}/submission_users", t),
    ("quiz-submission-users-submitted", f"/api/v1/courses/{C}/quizzes/{Q}/submission_users?submitted=false", t),
    ("quiz-submission-users-qs", f"/api/v1/courses/{C}/quizzes/{Q}/submission_users?include[]=quiz_submissions", t),
    ("outcome-results", f"/api/v1/courses/{C}/outcome_results", t),
    ("outcome-results-users", f"/api/v1/courses/{C}/outcome_results?include[]=users", t),
    ("outcome-rollups", f"/api/v1/courses/{C}/outcome_rollups", t),
    ("outcome-rollups-users", f"/api/v1/courses/{C}/outcome_rollups?include[]=users&per_page=3", t),
]
