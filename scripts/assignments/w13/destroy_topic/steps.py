mask = {"lti_context_id"}
steps = [
    ("student 401", "DELETE", "/api/v1/courses/{course}/assignments/{asg}", None, "student"),
    ("destroy graded topic", "DELETE", "/api/v1/courses/{course}/assignments/{asg}", None, "teacher"),
    ("topic gone", "GET", "/api/v1/courses/{course}/discussion_topics/{topic}", None, "teacher"),
    ("assignment gone", "GET", "/api/v1/courses/{course}/assignments/{asg}", None, "teacher"),
]
