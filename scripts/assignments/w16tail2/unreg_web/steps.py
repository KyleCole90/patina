steps = [
    # GET /assignments
    ("assignments#index logged out", "GET", "/assignments", None, None),
    ("assignments#index student", "GET", "/assignments", None, "s1_pid"),
    ("assignments#index teacher", "GET", "/assignments", None, "teacher_pid"),
    # GET /assignments/:id (Accept: application/json via default twin_diff)
    ("assignments#show no-ctx logged out json", "GET", "/assignments/{a_non_tool_id}", None, None),
    ("assignments#show no-ctx logged in json", "GET", "/assignments/{a_non_tool_id}", None, "teacher_pid"),
    # assign_peer_review
    ("assign_peer_review logged out", "POST", "/courses/{course_id}/assignments/{a_pr_id}/peer_reviews/users/{s1_id}", {"reviewee_id": "{s2_id}"}, None),
    ("assign_peer_review student refused", "POST", "/courses/{course_id}/assignments/{a_pr_id}/peer_reviews/users/{s1_id}", {"reviewee_id": "{s2_id}"}, "s1_pid"),
    ("assign_peer_review teacher ok", "POST", "/courses/{course_id}/assignments/{a_pr_id}/peer_reviews/users/{s1_id}", {"reviewee_id": "{s2_id}"}, "teacher_pid"),
    # tool_launch (non-external-tool redirect)
    ("tool_launch logged out", "GET", "/courses/{course_id}/assignments/{a_non_tool_id}/tool_launch", None, None),
    ("tool_launch non-tool redirect", "GET", "/courses/{course_id}/assignments/{a_non_tool_id}/tool_launch", None, "teacher_pid"),
    ("tool_launch student non-tool redirect", "GET", "/courses/{course_id}/assignments/{a_non_tool_id}/tool_launch", None, "s1_pid"),
    # publish_quizzes & unpublish_quizzes
    ("publish_quizzes logged out", "POST", "/courses/{course_id}/assignments/publish/quiz", {"quizzes": ["{a_q1_id}"]}, None),
    ("publish_quizzes student refused", "POST", "/courses/{course_id}/assignments/publish/quiz", {"quizzes": ["{a_q1_id}"]}, "s1_pid"),
    ("publish_quizzes teacher ok", "POST", "/courses/{course_id}/assignments/publish/quiz", {"quizzes": ["{a_q1_id}", "{a_q2_id}"]}, "teacher_pid"),
    ("unpublish_quizzes logged out", "POST", "/courses/{course_id}/assignments/unpublish/quiz", {"quizzes": ["{a_q3_id}"]}, None),
    ("unpublish_quizzes student refused", "POST", "/courses/{course_id}/assignments/unpublish/quiz", {"quizzes": ["{a_q3_id}"]}, "s1_pid"),
    ("unpublish_quizzes teacher ok", "POST", "/courses/{course_id}/assignments/unpublish/quiz", {"quizzes": ["{a_q3_id}", "{a_q1_id}"]}, "teacher_pid"),
]
new_id_paths = [("assessment_request", "id")]
mask = {"asset_id", "assessor_asset_id"}
