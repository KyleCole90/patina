"""gradebooks#change_gradebook_column_size (user preference write)."""
DB_QUERIES = ["SELECT string_agg(concat_ws('|', user_id, key, sub_key, value), E'\\n' ORDER BY user_id, key, sub_key) FROM user_preference_values",
              "SELECT string_agg(concat_ws('|', id, preferences, updated_at), E'\\n' ORDER BY id) FROM users",
              "SELECT count(*) FROM error_reports"]

def cases(s):
    c1, c2 = s["c1"], s["c2"]
    p = lambda c: f"/courses/{c}/gradebook/change_gradebook_column_size"
    out = []
    for who in ["student_session", "outsider_session", "teacher", None]:
        out.append((who, "POST", p(c1), [("column_id", "assignment_1"), ("column_size", "99")]))
    out += [("teacher_session", "POST", p(c1), [("column_id", "assignment_1"), ("column_size", "120")]),
            ("teacher_session", "POST", p(c1), [("column_id", "assignment_2"), ("column_size", "80")]),
            ("teacher_session", "POST", p(c1), [("column_id", "assignment_1"), ("column_size", "130")]),
            ("teacher_session", "POST", p(c1), [("column_id", "student"), ("column_size", "200")]),
            ("teacher_session", "POST", p(c1), [("column_id", "total_grade"), ("column_size", "50")], {"X-Requested-With": "XMLHttpRequest"}),
            ("teacher_session", "POST", p(c2), [("column_id", "assignment_1"), ("column_size", "120")]),
            ("admin_session", "POST", p(c2), [("column_id", "assignment_9"), ("column_size", "77")]),
            ("teacher_session", "POST", p(c1), [("column_id", "x")]),
            ("teacher_session", "POST", p(999999), [("column_id", "x"), ("column_size", "1")])]
    return out
