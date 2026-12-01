A = "/api/v1/courses/{course}/assignments/{asg}/overrides"
steps = [
    ("create section", "POST", A, [("assignment_override[course_section_id]", "{sec}"), ("assignment_override[due_at]", "2031-03-04T05:06:07Z")], "teacher"),
    ("create adhoc", "POST", A, [("assignment_override[student_ids][]", "{student_user}"), ("assignment_override[title]", "Kid"), ("assignment_override[lock_at]", "2031-04-04T05:06:07Z")], "teacher"),
    ("update", "PUT", A + "/{ov_u}", [("assignment_override[due_at]", "2032-03-04T05:06:07Z")], "teacher"),
    ("update same", "PUT", A + "/{ov_u}", [("assignment_override[due_at]", "2032-03-04T05:06:07Z")], "teacher"),
    ("batch update", "PUT", "/api/v1/courses/{course}/assignments/overrides", [("assignment_overrides[][id]", "{ov_u}"), ("assignment_overrides[][assignment_id]", "{asg}"), ("assignment_overrides[][due_at]", "2033-03-04T05:06:07Z")], "teacher"),
    ("destroy", "DELETE", A + "/{ov_d}", None, "teacher"),
]
mask = {"id"}
