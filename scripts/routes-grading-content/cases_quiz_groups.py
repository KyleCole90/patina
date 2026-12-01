"""quizzes/quiz_groups index/show/update(PATCH)/destroy/reorder off the API."""
DB_QUERIES = ["SELECT string_agg(concat_ws('|', id, name, pick_count, question_points, position, updated_at), ',' ORDER BY id) FROM quiz_groups",
              "SELECT string_agg(concat_ws('|', id, quiz_group_id, position), ',' ORDER BY id) FROM quiz_questions",
              "SELECT string_agg(concat_ws('|', id, workflow_state, updated_at), ',' ORDER BY id) FROM quizzes",
              "SELECT count(*) FROM error_reports"]

def cases(s):
    c1, q, g, qq = s["c1"], s["quiz"], s["qg"], s["qq"]
    b = f"/courses/{c1}/quizzes/{q}/groups"
    out = []
    for who in ["student_session", "outsider_session", "teacher", None, "teacher_session"]:
        out += [(who, "GET", b, None),
                (who, "GET", f"{b}/{g}", None),
                (who, "GET", f"{b}/{g}", None, {"X-Requested-With": "XMLHttpRequest"}),
                (who, "PATCH", f"{b}/{g}", {"quiz_groups": [{"name": "G " + str(who), "pick_count": 1}]}),
                (who, "POST", f"{b}/{g}/reorder", {"order": [{"type": "question", "id": qq}]})]
    out += [("teacher_session", "GET", f"{b}/999999", None),
            ("teacher_session", "DELETE", f"{b}/999999", None),
            ("student_session", "DELETE", f"{b}/{g}", None),
            ("teacher_session", "DELETE", f"{b}/{g}", None),
            ("teacher_session", "GET", b, None)]
    return out
