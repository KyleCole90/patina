accept = "text/html"
steps = [
    ("index html logged out", "GET", "/assignments", None, None),
    ("index html logged in", "GET", "/assignments", None, "teacher_pid"),
    ("show no-ctx html logged out", "GET", "/assignments/{a_non_tool_id}", None, None),
    ("tool_launch html logged out", "GET", "/courses/{course_id}/assignments/{a_tool_id}/tool_launch", None, None),
    ("tool_launch html non-tool redirect", "GET", "/courses/{course_id}/assignments/{a_non_tool_id}/tool_launch", None, "teacher_pid"),
    ("tool_launch html student refused unpub", "GET", "/courses/{course_id}/assignments/{a_unpub_tool_id}/tool_launch", None, "s1_pid"),
    ("tool_launch html lti teacher", "GET", "/courses/{course_id}/assignments/{a_tool_id}/tool_launch", None, "teacher_pid"),
    ("assign_peer_review html redirect", "POST", "/courses/{course_id}/assignments/{a_pr_id}/peer_reviews/users/{s1_id}", [("reviewee_id", "{s2_id}")], "teacher_pid"),
    ("publish_quizzes html redirect", "POST", "/courses/{course_id}/assignments/publish/quiz", [("quizzes[]", "{a_q_id}")], "teacher_pid"),
    ("unpublish_quizzes html redirect", "POST", "/courses/{course_id}/assignments/unpublish/quiz", [("quizzes[]", "{a_q_id}")], "teacher_pid"),
]
mask = {"LTI_TOOL_FORM_ID", "anonymous_id", "current_user_usage_metrics_id", "current_user_uuid", "user_cache_key"}
