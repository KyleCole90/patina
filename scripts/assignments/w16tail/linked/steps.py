import json, os
B = json.load(open(os.path.join(os.environ["STEPS_DIR"], "bodies.json")))
A = "/api/v1/courses/{course_id}/assignments/{%s}"
mask = {"secure_params", "lti_context_id", "due_at", "all_day_date"}
steps = [
    ("student refused", "PUT", A % "quiz_a", {"assignment": {"name": "nope"}}, "s1_pid"),
    ("quiz index edit", "PUT", A % "quiz_a", {"assignment": B["quiz"]}, "teacher_pid"),
    ("topic index edit", "PUT", A % "topic_a", {"assignment": B["topic"]}, "teacher_pid"),
    ("checkpointed no-op", "PUT", A % "cp_a", {"assignment": B["cp"]}, "teacher_pid"),
    ("calendar modal", "PUT", A % "cal_a", [("assignment[name]", "Test Title"), ("assignment[due_at]", "2031-12-03T12:24:00.000Z"),
                                            ("assignment[assignment_group_id]", "{ag_id}"), ("assignment[important_dates]", "false")], "teacher_pid"),
    ("quiz again unchanged", "PUT", A % "quiz_a", {"assignment": B["quiz"]}, "teacher_pid"),
    ("index create quiz", "POST", "/api/v1/courses/{course_id}/assignments",
     {"assignment": {"publishable": True, "hidden": False, "unpublishable": True, "assignment_group_id": "{ag_id}", "name": "New Quiz",
                     "due_at": None, "points_possible": 0, "post_to_sis": False, "submission_types": ["online_quiz"]}}, "teacher_pid"),
]
new_id_paths = [("id",)]
mask = mask | {"quiz_id", "html_url", "submissions_download_url"}
