"""assignment_groups#index off the API (/courses/:id/assignment_groups)."""
DB_QUERIES = ["SELECT count(*) FROM error_reports"]

def cases(s):
    c1, c2 = s["c1"], s["c2"]
    p = lambda c, q="": f"/courses/{c}/assignment_groups{q}"
    out = []
    for who in ["teacher_session", "student_session", "outsider_session", "admin_session", "teacher", None]:
        out += [(who, "GET", p(c1), None),
                (who, "GET", p(c1, "?include[]=assignments"), None, {"Accept": "application/json"}),
                (who, "GET", p(c2), None, {"X-Requested-With": "XMLHttpRequest", "Accept": "application/json"})]
    out += [("teacher_session", "GET", p(c1, "?include[]=assignments&include[]=submission&per_page=1"), None),
            ("teacher_session", "GET", p(c1), None, {"Accept": "text/html,application/xhtml+xml,*/*;q=0.8"}),
            ("teacher_session", "GET", p(999999), None),
            ("teacher_session", "GET", p(c1, ".json"), None)]
    return out
