steps = [
    ("show topic", "GET", "/api/v1/courses/{course}/discussion_topics/{topic}", None, "teacher"),
    ("update title", "PUT", "/api/v1/courses/{course}/discussion_topics/{topic}", {"title": "Renamed DTA"}, "teacher"),
    ("update message", "PUT", "/api/v1/courses/{course}/discussion_topics/{topic}", {"message": "<p>new <b>body</b></p>", "require_initial_post": "1"}, "teacher"),
    ("student show", "GET", "/api/v1/courses/{course}/discussion_topics/{topic}", None, "student"),
    ("assignment include topic", "GET", "/api/v1/courses/{course}/assignments/{asg}?include[]=discussion_topic", None, "teacher"),
]
steps += [
    ("update assignment points", "PUT", "/api/v1/courses/{course}/discussion_topics/{topic}", {"assignment": {"points_possible": 12}}, "teacher"),
    ("update assignment name+points", "PUT", "/api/v1/courses/{course}/discussion_topics/{topic}", {"title": "T2", "assignment": {"points_possible": 7, "grading_type": "points"}}, "teacher"),
    ("student update 403", "PUT", "/api/v1/courses/{course}/discussion_topics/{topic}", {"assignment": {"points_possible": 3}}, "student"),
    ("show after", "GET", "/api/v1/courses/{course}/assignments/{asg}?include[]=discussion_topic", None, "teacher"),
]
steps += [
    ("override fields", "PUT", "/api/v1/courses/{course}/discussion_topics/{topic}", {"assignment": {"points_possible": 15, "grading_type": "percent", "due_at": "2031-01-02T03:04:05Z", "name": "override!"}}, "teacher"),
    ("dates", "PUT", "/api/v1/courses/{course}/discussion_topics/{topic}", {"assignment": {"unlock_at": "2031-01-01T00:00:00Z", "lock_at": "2031-02-01T00:00:00Z"}}, "teacher"),
    ("clear dates", "PUT", "/api/v1/courses/{course}/discussion_topics/{topic}", {"assignment": {"unlock_at": None, "lock_at": None}}, "teacher"),
    ("ungrade", "PUT", "/api/v1/courses/{course}/discussion_topics/{topic}", {"assignment": {"set_assignment": False}}, "teacher"),
    ("regrade", "PUT", "/api/v1/courses/{course}/discussion_topics/{topic}", {"assignment": {"points_possible": 100}}, "teacher"),
]
steps = [s for s in steps if s[0] != "update message"] + [s for s in steps if s[0] == "update message"]
steps += [
    ("due future", "PUT", "/api/v1/courses/{course}/discussion_topics/{topic}", {"assignment": {"due_at": "2031-01-02T03:04:05Z"}}, "teacher"),
    ("lock before due", "PUT", "/api/v1/courses/{course}/discussion_topics/{topic}", {"locked": True}, "teacher"),
    ("show after lock", "GET", "/api/v1/courses/{course}/discussion_topics/{topic}", None, "teacher"),
]
