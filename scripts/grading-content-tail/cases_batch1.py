"""Batch 1: fixes to existing Rust handlers + held-back PATCH/alias twins:
- PUT/PATCH /courses/:c1/quizzes/:quiz
- PUT/PATCH /courses/:c1/quizzes/:quiz/groups/:qg
- PUT/PATCH /courses/:c1/quizzes/:quiz/questions/:qq
- GET /courses/:c1/gradebook_uploads/new, /gradebook_upload/new
- GET /courses/:c1/gradebook_upload, /gradebook_uploads/:id
- POST /courses/:c1/gradebook_upload
- PUT/PATCH /page_views/:id
"""

DB_QUERIES = [
    "SELECT string_agg(concat_ws('|', id, title, description, points_possible, workflow_state, time_limit, updated_at), ',' ORDER BY id) FROM quizzes",
    "SELECT string_agg(concat_ws('|', id, name, pick_count, question_points, position, updated_at), ',' ORDER BY id) FROM quiz_groups",
    "SELECT string_agg(concat_ws('|', id, quiz_group_id, position, question_data, updated_at), ',' ORDER BY id) FROM quiz_questions",
    "SELECT string_agg(concat_ws('|', id, name, question_data, updated_at), ',' ORDER BY id) FROM assessment_questions",
    "SELECT string_agg(concat_ws('|', id, course_id, user_id, progress_id), ',' ORDER BY id) FROM gradebook_uploads",
    "SELECT count(*) FROM versions",
    "SELECT count(*) FROM delayed_jobs",
    "SELECT count(*) FROM error_reports",
]

def cases(s):
    c1, c2 = s["c1"], s["c2"]
    out = []
    # Quizzes, quiz groups, quiz questions PUT and PATCH
    for method in ("PUT", "PATCH"):
        for who in ["student_session", "outsider_session", None, "teacher", "teacher_session"]:
            out += [
                (who, method, f"/courses/{c1}/quizzes/{s['quiz2']}", [("quiz[title]", f"Q {method} {who}"), ("quiz[time_limit]", "20")]),
                (who, method, f"/courses/{c1}/quizzes/{s['quiz']}/groups/{s['qg']}", {"quiz_groups": [{"name": f"G {method} {who}", "pick_count": 1, "question_points": 3}]}),
                (who, method, f"/courses/{c1}/quizzes/{s['quiz']}/questions/{s['qq']}", [
                    ("question[question_name]", f"QQ {method} {who}"),
                    ("question[question_type]", "true_false_question"),
                    ("question[question_text]", "<p>Updated?</p>"),
                    ("question[points_possible]", "2"),
                    ("question[answers][0][id]", "1001"),
                    ("question[answers][0][answer_text]", "True"),
                    ("question[answers][0][answer_weight]", "100"),
                    ("question[answers][1][id]", "1002"),
                    ("question[answers][1][answer_text]", "False"),
                    ("question[answers][1][answer_weight]", "0"),
                ]),
            ]
        # Partial update (omitting answers) to verify true_false answer key order preservation
        out.append(("teacher_session", method, f"/courses/{c1}/quizzes/{s['quiz']}/questions/{s['qq']}", [("question[question_name]", f"Partial {method}")]))
        # Missing quiz/group/question 404 off API
        out += [
            ("teacher_session", method, f"/courses/{c1}/quizzes/999999", [("quiz[title]", "Missing")]),
            ("teacher_session", method, f"/courses/{c1}/quizzes/{s['quiz']}/groups/999999", {"quiz_groups": [{"name": "Missing"}]}),
            ("teacher_session", method, f"/courses/{c1}/quizzes/{s['quiz']}/questions/999999", [("question[question_name]", "Missing")]),
        ]
    # Gradebook uploads new/show/create singular + plural (c1 has no upload; c2 has existing upload for outsider)
    for who in ["student_session", "outsider_session", None, "teacher", "teacher_session"]:
        out += [
            (who, "GET", f"/courses/{c1}/gradebook_uploads/new", None),
            (who, "GET", f"/courses/{c1}/gradebook_upload/new", None),
            (who, "GET", f"/courses/{c1}/gradebook_upload", None),
            (who, "GET", f"/courses/{c1}/gradebook_uploads/1", None),
            (who, "POST", f"/courses/{c1}/gradebook_upload", []),
        ]
    out += [
        ("outsider_session", "GET", f"/courses/{c2}/gradebook_uploads/new", None),
        ("outsider_session", "GET", f"/courses/{c2}/gradebook_upload/new", None),
        ("outsider_session", "GET", f"/courses/{c2}/gradebook_upload", None),
        ("outsider_session", "GET", f"/courses/{c2}/gradebook_uploads/{s['gb_up']}", None),
    ]
    # Page views PUT and PATCH (non-XHR and XHR)
    for method in ("PUT", "PATCH"):
        for who in ["student_session", None, "teacher", "teacher_session"]:
            out += [
                (who, method, "/page_views/00000000-0000-0000-0000-000000000001", [("interaction_seconds", "5")]),
            ]
        out.append(("teacher_session", method, "/page_views/00000000-0000-0000-0000-000000000001", [("interaction_seconds", "5")], {"X-Requested-With": "XMLHttpRequest"}))
    return out
