T = "/api/v1/courses/{course}/discussion_topics/{topic}"
steps = [
    ("due future", "PUT", T, {"assignment": {"due_at": "2031-01-02T03:04:05Z"}}, "teacher"),
    ("lock before due", "PUT", T, {"locked": True}, "teacher"),
    ("show", "GET", T, None, "teacher"),
]
