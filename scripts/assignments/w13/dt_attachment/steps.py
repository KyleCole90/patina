steps = [
    ("show topic", "GET", "/api/v1/courses/{course}/discussion_topics/{topic}", None, "teacher"),
    ("update title", "PUT", "/api/v1/courses/{course}/discussion_topics/{topic}", {"title": "Renamed DTA"}, "teacher"),
    ("update message", "PUT", "/api/v1/courses/{course}/discussion_topics/{topic}", {"message": "<p>new <b>body</b></p>", "require_initial_post": "1"}, "teacher"),
    ("student show", "GET", "/api/v1/courses/{course}/discussion_topics/{topic}", None, "student"),
    ("assignment include topic", "GET", "/api/v1/courses/{course}/assignments/{asg}?include[]=discussion_topic", None, "teacher"),
]
