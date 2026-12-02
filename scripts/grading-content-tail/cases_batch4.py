"""Batch 4: context_modules item routes + quizzes remaining routes:
- GET /courses/:course_id/modules/items/:id/choose
- GET /courses/:course_id/modules/items/:id/edit_mastery_paths
- GET /courses/:course_id/modules/items/sequence/:id
- GET /courses/:course_id/quizzes/:quiz_id/lockdown_browser_required
- GET /courses/:course_id/quizzes/:quiz_id/read_only
- GET /courses/:course_id/quizzes/:quiz_id/submission_html
- GET /courses/:course_id/quizzes/:quiz_id/submissions
"""

DB_QUERIES = [
    "SELECT count(*) FROM context_module_progressions",
    "SELECT count(*) FROM error_reports",
]

JSON_HDR = {"Accept": "application/json"}

def cases(s):
    c1 = s["c1"]
    tag_asg, tag_page = s["tag_asg"], s["tag_page"]
    asg, quiz = s["asg"], s["quiz"]
    out = []

    # 1. choose_mastery_path
    for who in [None, "teacher", "outsider_session", "teacher_session", "student_session"]:
        out.append((who, "GET", f"/courses/{c1}/modules/items/{tag_asg}/choose", None))

    # 2. edit_mastery_paths (assignment tag -> redirect; page tag -> 404; unauthorized student)
    for who in [None, "teacher", "outsider_session", "student_session", "teacher_session"]:
        out.append((who, "GET", f"/courses/{c1}/modules/items/{tag_asg}/edit_mastery_paths", None))
    out += [
        ("teacher_session", "GET", f"/courses/{c1}/modules/items/{tag_asg}/edit_mastery_paths?return_to=/courses/{c1}/modules", None),
        ("teacher_session", "GET", f"/courses/{c1}/modules/items/{tag_page}/edit_mastery_paths", None),
    ]

    # 3. item_details (sequence/:id)
    for who in [None, "teacher", "outsider_session", "student_session", "teacher_session"]:
        out.append((who, "GET", f"/courses/{c1}/modules/items/sequence/assignment_{asg}", None, JSON_HDR))
    out += [
        ("teacher_session", "GET", f"/courses/{c1}/modules/items/sequence/assignment_999999", None, JSON_HDR),
        ("teacher_session", "GET", f"/courses/{c1}/modules/items/sequence/content_tag_{tag_asg}", None, JSON_HDR),
    ]

    # 4. quizzes lockdown_browser_required, read_only, submission_html, quiz_submissions#index
    for who in [None, "teacher", "outsider_session", "student_session", "teacher_session"]:
        out += [
            (who, "GET", f"/courses/{c1}/quizzes/{quiz}/lockdown_browser_required", None),
            (who, "GET", f"/courses/{c1}/quizzes/{quiz}/read_only", None),
            (who, "GET", f"/courses/{c1}/quizzes/{quiz}/submission_html", None),
            (who, "GET", f"/courses/{c1}/quizzes/{quiz}/submissions", None),
        ]

    return out
