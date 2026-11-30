mask = {"lti_context_id"}
A = "/api/v1/courses/{course}/assignments/{plain}"
steps = [
    ("update with quiz_lti", "PUT", A, {"assignment": {"name": "UQL Renamed", "quiz_lti": True, "points_possible": 7}}, "teacher"),
    ("update quiz_lti only", "PUT", A, {"assignment": {"quiz_lti": "1"}}, "teacher"),
]
