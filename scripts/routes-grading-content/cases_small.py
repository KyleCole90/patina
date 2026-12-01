"""pv5 page views query API (404 unless config/pv5.yml), xsd schemas, and
quizzes#index through the AMS client glob routes."""
DB_QUERIES = ["SELECT count(*) FROM error_reports"]

def cases(s):
    u, c1, c2 = s["sub_user"], s["c1"], s["c2"]
    out = []
    for who in ["teacher", "student", "admin", "teacher_session", None]:
        out += [(who, "POST", f"/api/v1/users/{u}/page_views/query", [("start_date", "2026-01-01"), ("end_date", "2026-02-01")]),
                (who, "GET", f"/api/v1/users/{u}/page_views/query/abc", None),
                (who, "GET", f"/api/v1/users/{u}/page_views/query/abc/results", None),
                (who, "POST", "/api/v1/users/page_views/query", None),
                (who, "GET", "/api/v1/users/page_views/query/abc", None),
                (who, "GET", "/api/v1/users/page_views/query/abc/results", None)]
    for who in ["teacher_session", None]:
        out += [(who, "GET", "/xsd/cccv1p0.xsd", None),
                (who, "GET", "/xsd/nope.xsd", None),
                (who, "GET", "/xsd/cccv1p0", None)]
    for who in ["teacher_session", "student_session", "outsider_session", None]:
        for g in ["activity_builder", "take", "reports", "submission-confirmation", "submission-screen"]:
            out.append((who, "GET", f"/courses/{c1}/{g}/x/y", None))
    out += [("teacher_session", "GET", f"/courses/{c2}/take/1", None),
            ("teacher_session", "GET", f"/courses/{c1}/take/1.json", None),
            ("teacher_session", "GET", "/courses/999999/take/1", None)]
    return out
