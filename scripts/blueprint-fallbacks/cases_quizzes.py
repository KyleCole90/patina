"""Gate 1 cases for Area H: quizzes, quiz_groups, quiz_questions, question_banks blueprint fallbacks."""

DB_QUERIES = [
    "SELECT id, title, description, workflow_state FROM public.quizzes ORDER BY id",
    "SELECT id, quiz_id, name, pick_count, question_points FROM public.quiz_groups ORDER BY id",
    "SELECT id, quiz_id, workflow_state FROM public.quiz_questions ORDER BY id",
    "SELECT id, title, workflow_state FROM public.assessment_question_banks ORDER BY id",
    "SELECT id, assessment_question_bank_id, name, workflow_state FROM public.assessment_questions ORDER BY id",
    "SELECT content_type, content_id, downstream_changes FROM public.master_courses_child_content_tags ORDER BY content_type, content_id",
]


def cases(s):
    cid = s["child_id"]
    mid = s["master_id"]
    return [
        # 1. Quizzes index HTML + all_quizzes API on master & child
        ("teacher_session", "GET", f"/courses/{mid}/quizzes", None),
        ("teacher_session", "GET", f"/courses/{cid}/quizzes", None),
        ("teacher", "GET", f"/api/v1/courses/{mid}/all_quizzes", None),
        ("teacher", "GET", f"/api/v1/courses/{cid}/all_quizzes", None),
        ("outsider", "GET", f"/api/v1/courses/{cid}/all_quizzes", None),
        (None, "GET", f"/api/v1/courses/{cid}/all_quizzes", None),

        # 2. Quizzes API create in blueprint child course + update locked/unlocked + destroy locked/unlocked
        ("teacher", "POST", f"/api/v1/courses/{cid}/quizzes",
         {"quiz": {"title": "New Child Quiz"}}),
        ("teacher", "PUT", f"/api/v1/courses/{cid}/quizzes/{s['cq_locked_id']}",
         {"quiz": {"title": "Blocked Quiz Title"}}),
        ("teacher", "PUT", f"/api/v1/courses/{cid}/quizzes/{s['cq_unlocked_id']}",
         {"quiz": {"title": "Updated Unlocked Quiz"}}),
        ("teacher", "DELETE", f"/api/v1/courses/{cid}/quizzes/{s['cq_locked_id']}", None),
        ("teacher", "DELETE", f"/api/v1/courses/{cid}/quizzes/{s['cq_del_id']}", None),
        ("outsider", "DELETE", f"/api/v1/courses/{cid}/quizzes/{s['cq_unlocked_id']}", None),
        (None, "DELETE", f"/api/v1/courses/{cid}/quizzes/{s['cq_unlocked_id']}", None),

        # 3. Classic web quizzes create/update/destroy/publish on child course
        ("teacher_session", "DELETE", f"/courses/{cid}/quizzes/{s['cq_locked_id']}", None, {"Accept": "application/json"}),
        ("teacher_session", "DELETE", f"/courses/{cid}/quizzes/{s['cq_del_web_id']}", None, {"Accept": "application/json"}),

        # 4. Quiz groups create/update on locked & unlocked child quiz
        ("teacher", "POST", f"/api/v1/courses/{cid}/quizzes/{s['cq_locked_id']}/groups",
         {"quiz_groups": [{"name": "Blocked Group", "pick_count": 1, "question_points": 2}]}),
        ("teacher", "POST", f"/api/v1/courses/{cid}/quizzes/{s['cq_unlocked_id']}/groups",
         {"quiz_groups": [{"name": "New Group", "pick_count": 1, "question_points": 2}]}),
        ("teacher", "PUT", f"/api/v1/courses/{cid}/quizzes/{s['cq_locked_id']}/groups/{s['qg_locked_id']}",
         {"quiz_groups": [{"name": "Blocked Rename", "pick_count": 2, "question_points": 3}]}),
        ("teacher", "PUT", f"/api/v1/courses/{cid}/quizzes/{s['cq_unlocked_id']}/groups/{s['qg_unlocked_id']}",
         {"quiz_groups": [{"name": "Renamed Group", "pick_count": 2, "question_points": 3}]}),

        # 5. Quiz questions create/update/destroy on locked & unlocked child quiz
        ("teacher", "POST", f"/api/v1/courses/{cid}/quizzes/{s['cq_locked_id']}/questions",
         {"question": {"question_name": "Blocked Q", "question_type": "essay_question", "question_text": "No"}}),
        ("teacher", "POST", f"/api/v1/courses/{cid}/quizzes/{s['cq_unlocked_id']}/questions",
         {"question": {"question_name": "New Q", "question_type": "essay_question", "question_text": "Yes"}}),
        ("teacher", "PUT", f"/api/v1/courses/{cid}/quizzes/{s['cq_locked_id']}/questions/{s['qq_locked_id']}",
         {"question": {"question_name": "Blocked Edit", "question_type": "essay_question", "question_text": "No"}}),
        ("teacher", "PUT", f"/api/v1/courses/{cid}/quizzes/{s['cq_unlocked_id']}/questions/{s['qq_unlocked_id']}",
         {"question": {"question_name": "Edited Q", "question_type": "essay_question", "question_text": "Edited"}}),
        ("teacher", "DELETE", f"/api/v1/courses/{cid}/quizzes/{s['cq_locked_id']}/questions/{s['qq_locked_id']}", None),
        ("teacher", "DELETE", f"/api/v1/courses/{cid}/quizzes/{s['cq_unlocked_id']}/questions/{s['qq_unlocked_del_id']}", None),

        # 6. Question banks & assessment questions update/destroy/create
        ("teacher_session", "PUT", f"/courses/{cid}/question_banks/{s['cb_locked_id']}",
         {"assessment_question_bank": {"title": "Blocked Bank"}}, {"Accept": "application/json"}),
        ("teacher_session", "PUT", f"/courses/{cid}/question_banks/{s['cb_unlocked_id']}",
         {"assessment_question_bank": {"title": "Updated Bank"}}, {"Accept": "application/json"}),
        ("teacher_session", "DELETE", f"/courses/{cid}/question_banks/{s['cb_del_id']}", None, {"Accept": "application/json"}),
        ("teacher_session", "POST", f"/courses/{cid}/question_banks/{s['cb_locked_id']}/assessment_questions",
         {"assessment_question": {"form_question_data": {"question_name": "Blocked AQ", "question_type": "essay_question", "question_text": "No"}}},
         {"Accept": "application/json"}),
        ("teacher_session", "POST", f"/courses/{cid}/question_banks/{s['cb_unlocked_id']}/assessment_questions",
         {"assessment_question": {"form_question_data": {"question_name": "New AQ", "question_type": "essay_question", "question_text": "Yes"}}},
         {"Accept": "application/json"}),
        ("teacher_session", "PUT", f"/courses/{cid}/question_banks/{s['cb_locked_id']}/assessment_questions/{s['aq_locked_id']}",
         {"assessment_question": {"form_question_data": {"question_name": "Blocked AQ Edit", "question_type": "essay_question", "question_text": "No"}}},
         {"Accept": "application/json"}),
        ("teacher_session", "PUT", f"/courses/{cid}/question_banks/{s['cb_unlocked_id']}/assessment_questions/{s['aq_unlocked_id']}",
         {"assessment_question": {"form_question_data": {"question_name": "Edited AQ", "question_type": "essay_question", "question_text": "Edited"}}},
         {"Accept": "application/json"}),
        ("teacher_session", "DELETE", f"/courses/{cid}/question_banks/{s['cb_unlocked_id']}/assessment_questions/{s['aq_del_id']}",
         None, {"Accept": "application/json"}),
    ]
