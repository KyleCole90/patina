O = "/api/v1/courses/{course_id}/assignments/{asg_id}/overrides/{ov_id}.json"
steps = [
    ("change students", "PUT", O, {"assignment_override": {"student_ids": ["{new_id}"]}}, "teacher_pid"),
    ("title only", "PUT", O, {"assignment_override": {"title": "renamed", "student_ids": ["{new_id}"]}}, "teacher_pid"),
]
