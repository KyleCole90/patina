T = "/api/v1/courses/{course}/discussion_topics/{topic}"
A = "/api/v1/courses/{course}/assignments"
steps = [
    ("topic due", "PUT", T, {"assignment": {"due_at": "2026-01-01T01:02:03Z"}}, "teacher"),
    ("api due", "PUT", A + "/{plain}", {"assignment": {"due_at": "2026-03-04T05:06:07Z"}}, "teacher"),
    ("api unlock lock", "PUT", A + "/{plain}", {"assignment": {"unlock_at": "2026-01-01T00:00:00Z", "lock_at": "2032-01-01T00:00:00Z"}}, "teacher"),
    ("api clear due", "PUT", A + "/{plain}", {"assignment": {"due_at": ""}}, "teacher"),
    ("show all dates", "GET", A + "/{plain}?all_dates=1&include[]=overrides", None, "teacher"),
    ("student show", "GET", A + "/{plain}", None, "s1"),
    ("topic show", "GET", T, None, "teacher"),
]
