"""blackout_dates#index/show/new/create/update/destroy, Course and Account."""
DB_QUERIES = ["SELECT string_agg(concat_ws('|', id, context_type, context_id, start_date, end_date, event_title, "
              "created_at, updated_at, root_account_id), E'\\n' ORDER BY id) FROM blackout_dates",
              "SELECT count(*) FROM error_reports"]

def cases(s):
    c1, c2, sub = s["c1"], s["c2"], s["sub_id"]
    cb = lambda c, rest="": f"/api/v1/courses/{c}/blackout_dates{rest}"
    ab = lambda a, rest="": f"/api/v1/accounts/{a}/blackout_dates{rest}"
    bd1, bd2, bd3, bda, bds = s["bd1"], s["bd2"], s["bd3"], s["bda"], s["bds"]
    out = []
    # reads, every user
    for who in ["teacher", "student", "outsider", "admin", None]:
        out += [(who, "GET", cb(c1), None), (who, "GET", cb(c1, f"/{bd1}"), None), (who, "GET", cb(c1, "/new"), None),
                (who, "GET", ab("self"), None), (who, "GET", ab(sub, f"/{bds}"), None), (who, "GET", ab(sub, "/new"), None)]
    out += [("teacher", "GET", cb(c1, f"/{bd3}"), None),          # other course's date: 404 before auth
            ("student", "GET", cb(c1, "/999999"), None),
            ("teacher", "GET", cb(999999), None),
            ("admin", "GET", ab(999999), None),
            ("admin", "GET", ab(sub, f"/{bda}"), None),            # root's date via sub
            ("teacher", "GET", cb(c1), None, {"Accept": "application/json+canvas-string-ids"}),
            ("teacher", "GET", cb(c1, f"/{bd1}"), None, {"Accept": "application/json+canvas-string-ids"}),
            ("admin", "GET", cb(c2), None),
            ("admin", "GET", ab(sub), None)]
    f = lambda **kw: [(f"blackout_date[{k}]", v) for k, v in kw.items()]
    # writes, refused first
    for who in ["student", "outsider", None]:
        out += [(who, "POST", cb(c1), f(event_title="x", start_date="2026-01-01", end_date="2026-01-02")),
                (who, "PUT", cb(c1, f"/{bd1}"), f(event_title="hacked")),
                (who, "DELETE", cb(c1, f"/{bd2}"), None),
                (who, "POST", ab(sub), f(event_title="x", start_date="2026-01-01", end_date="2026-01-02")),
                (who, "DELETE", ab(sub, f"/{bds}"), None)]
    out += [("teacher", "POST", ab(sub), f(event_title="x", start_date="2026-01-01", end_date="2026-01-02")),
            ("teacher", "POST", cb(c1), f(event_title="New", start_date="2026-01-05", end_date="2026-01-06")),
            ("teacher", "POST", cb(c1), {"blackout_date": {"event_title": "J", "start_date": "2026-03-01T05:00:00Z", "end_date": "2026-03-01", "context_id": 99}}),
            ("teacher", "POST", cb(c1), f(event_title="", start_date="2026-01-05", end_date="2026-01-01")),
            ("teacher", "POST", cb(c1), f(event_title="x" * 256, start_date="2026-01-05")),
            ("teacher", "POST", cb(c1), f(event_title="  ", end_date="", start_date="2026-02-30")),
            ("teacher", "POST", cb(c1), f(event_title="x")),
            ("teacher", "POST", cb(c1), [("foo", "1")]),
            ("teacher", "POST", cb(c1), [("blackout_date", "")]),
            ("teacher", "PUT", cb(c1, f"/{bd1}"), f(event_title="Z", end_date="2026-06-13", start_date="2026-06-11")),
            ("teacher", "PUT", cb(c1, f"/{bd1}"), f(event_title="Z")),
            ("teacher", "PUT", cb(c1, f"/{bd1}"), f(bogus="1")),
            ("teacher", "PUT", cb(c1, f"/{bd1}"), f(end_date="2020-01-01")),
            ("teacher", "PUT", cb(c1, f"/{bd1}"), f(event_title="   ")),
            ("teacher", "PUT", cb(c1, f"/{bd1}"), {"blackout_date": {"event_title": None}}),
            ("teacher", "PUT", cb(c1, f"/{bd1}"), [("x", "1")]),
            ("teacher", "PUT", cb(c1, f"/{bd3}"), f(event_title="other")),
            ("admin", "PUT", ab(sub, f"/{bds}"), f(start_date="2026-08-04")),
            ("admin", "POST", ab("self"), f(event_title="Root", start_date="2026-09-01", end_date="2026-09-01")),
            ("admin", "POST", cb(c2), f(event_title="Adm", start_date="2026-09-01", end_date="2026-09-03")),
            ("teacher", "DELETE", cb(c1, f"/{bd2}"), None),
            ("teacher", "DELETE", cb(c1, f"/{bd2}"), None),
            ("teacher", "DELETE", cb(c1, f"/{bd3}"), None),
            ("admin", "DELETE", ab("self", f"/{bda}"), None),
            ("teacher", "GET", cb(c1), None),
            ("admin", "GET", ab("self"), None)]
    return out
