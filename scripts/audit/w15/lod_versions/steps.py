D = "/api/v1/courses/{course}/assignments/{asg}/date_details"
steps = [
    ("dates", "PUT", D, {"due_at": "2031-05-06T07:08:09Z"}, "teacher"),
    ("same dates", "PUT", D, {"due_at": "2031-05-06T07:08:09Z"}, "teacher"),
    ("overrides", "PUT", D, {"assignment_overrides": [{"id": "{ov}", "course_section_id": "{sec0}", "due_at": "2032-01-01T00:00:00Z"},
                                                       {"course_section_id": "{sec}", "due_at": "2032-02-02T00:00:00Z"}]}, "teacher"),
    ("show", "GET", D, None, "teacher"),
    ("page dates", "PUT", "/api/v1/courses/{course}/pages/{page}/date_details", {"lock_at": "2031-06-06T00:00:00Z"}, "teacher"),
    ("page same", "PUT", "/api/v1/courses/{course}/pages/{page}/date_details", {"lock_at": "2031-06-06T00:00:00Z"}, "teacher"),
    ("page overrides", "PUT", "/api/v1/courses/{course}/pages/{page}/date_details", {"assignment_overrides": [
        {"id": "{pov}", "course_section_id": "{sec0}", "unlock_at": "2032-01-01T00:00:00Z"}, {"course_section_id": "{sec}"}]}, "teacher"),
    ("page drop override", "PUT", "/api/v1/courses/{course}/pages/{page}/date_details", {"assignment_overrides": [{"course_section_id": "{sec}"}]}, "teacher"),
    ("topic overrides", "PUT", "/api/v1/courses/{course}/discussion_topics/{topic}/date_details", {"assignment_overrides": [{"course_section_id": "{sec}"}]}, "teacher"),
]
mask = {"id"}
