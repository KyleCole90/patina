mask = {"due_at", "all_day_date"}
steps = [
    ("move student", "PUT", "/api/v1/courses/{course}/assignments/{asg}/overrides/{ov}.json",
     {"assignment_override": {"student_ids": ["{s2_user}"]}}, "teacher"),
]
