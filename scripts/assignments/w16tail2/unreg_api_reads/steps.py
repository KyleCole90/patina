steps = [
    # user_index
    ("user_index logged out", "GET", "/api/v1/users/{s1_id}/courses/{course_id}/assignments", None, None),
    ("user_index s2 refused on s1", "GET", "/api/v1/users/{s1_id}/courses/{course_id}/assignments", None, "s2_pid"),
    ("user_index outsider refused", "GET", "/api/v1/users/{s1_id}/courses/{course_id}/assignments", None, "out_pid"),
    ("user_index teacher views s1", "GET", "/api/v1/users/{s1_id}/courses/{course_id}/assignments", None, "teacher_pid"),
    ("user_index s1 views self", "GET", "/api/v1/users/self/courses/{course_id}/assignments", None, "s1_pid"),
    ("user_index observer views s1", "GET", "/api/v1/users/{s1_id}/courses/{course_id}/assignments", None, "obs_pid"),
    ("user_index teacher with include submission+all_dates", "GET", "/api/v1/users/{s1_id}/courses/{course_id}/assignments?include[]=submission&include[]=all_dates", None, "teacher_pid"),
    ("user_index missing user 404", "GET", "/api/v1/users/999999999/courses/{course_id}/assignments", None, "teacher_pid"),
    # student_group_members
    ("group_members logged out", "GET", "/api/v1/courses/{course_id}/assignments/{a_grp_id}/users/{s1_id}/group_members", None, None),
    ("group_members outsider refused", "GET", "/api/v1/courses/{course_id}/assignments/{a_grp_id}/users/{s1_id}/group_members", None, "out_pid"),
    ("group_members group assignment", "GET", "/api/v1/courses/{course_id}/assignments/{a_grp_id}/users/{s1_id}/group_members", None, "teacher_pid"),
    ("group_members non-group assignment", "GET", "/api/v1/courses/{course_id}/assignments/{a_pub_id}/users/{s1_id}/group_members", None, "teacher_pid"),
    ("group_members student reads own", "GET", "/api/v1/courses/{course_id}/assignments/{a_grp_id}/users/{s1_id}/group_members", None, "s1_pid"),
    ("group_members missing student 404", "GET", "/api/v1/courses/{course_id}/assignments/{a_grp_id}/users/999999999/group_members", None, "teacher_pid"),
    # rubric_data
    ("rubric_data logged out", "GET", "/courses/{course_id}/assignments/{a_pub_id}/rubric_data", None, None),
    ("rubric_data student refused", "GET", "/courses/{course_id}/assignments/{a_pub_id}/rubric_data", None, "s1_pid"),
    ("rubric_data with active rubric", "GET", "/courses/{course_id}/assignments/{a_pub_id}/rubric_data", None, "teacher_pid"),
    ("rubric_data without rubric", "GET", "/courses/{course_id}/assignments/{a_grp_id}/rubric_data", None, "teacher_pid"),
    ("rubric_data missing assignment 404", "GET", "/courses/{course_id}/assignments/999999999/rubric_data", None, "teacher_pid"),
]
mask = {"anonymous_id", "current_user_usage_metrics_id", "current_user_uuid", "user_cache_key"}
