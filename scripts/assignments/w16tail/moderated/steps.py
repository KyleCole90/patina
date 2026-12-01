import json, os
B = json.load(open(os.path.join(os.environ["STEPS_DIR"], "body.json")))
A = "/api/v1/courses/{course_id}/assignments/{asg_id}"
bad = json.loads(json.dumps(B)); bad["assignment"]["final_grader_id"] = "{student_id}"
mask = {"secure_params", "lti_context_id"}
steps = [
    ("student refused", "PUT", A, B, "student_pid"),
    ("final grader not an instructor", "PUT", A, bad, "teacher_pid"),
    ("enable moderation", "PUT", A, B, "teacher_pid"),
]
