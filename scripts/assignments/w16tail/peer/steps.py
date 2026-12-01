P = "/courses/{course_id}/assignments/{%s}/assign_peer_reviews"
accept = "text/html"
steps = [
    ("student refused", "POST", P % "asg_id", [("peer_review_count", "01")], "s1_pid"),
    ("spec: two students, one each", "POST", P % "asg_id", [("peer_review_count", "01")], "teacher_pid"),
    ("four students, two each", "POST", P % "asg2_id", [("peer_review_count", "2")], "teacher_pid"),
]
drop_env = {"current_user", "current_user_usage_metrics_id", "current_user_uuid", "user_cache_key", "current_user_id", "current_user_global_id"}
