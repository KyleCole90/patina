steps = [
    ("scan logged out", "POST", "/api/v1/courses/{c_on_id}/assignments/{a_clean_id}/accessibility/scan", {}, None),
    ("scan student refused", "POST", "/api/v1/courses/{c_on_id}/assignments/{a_clean_id}/accessibility/scan", {}, "s1_pid"),
    ("scan feature off refused", "POST", "/api/v1/courses/{c_off_id}/assignments/{a_off_id}/accessibility/scan", {}, "teacher_pid"),
    ("scan missing 404", "POST", "/api/v1/courses/{c_on_id}/assignments/999999999/accessibility/scan", {}, "teacher_pid"),
    ("scan clean html", "POST", "/api/v1/courses/{c_on_id}/assignments/{a_clean_id}/accessibility/scan", {}, "teacher_pid"),
    ("scan html with issue", "POST", "/api/v1/courses/{c_on_id}/assignments/{a_issue_id}/accessibility/scan", {}, "teacher_pid"),
    ("queue_scan logged out", "POST", "/api/v1/courses/{c_on_id}/assignments/{a_queue_id}/accessibility/queue_scan", {}, None),
    ("queue_scan student refused", "POST", "/api/v1/courses/{c_on_id}/assignments/{a_queue_id}/accessibility/queue_scan", {}, "s1_pid"),
    ("queue_scan feature off refused", "POST", "/api/v1/courses/{c_off_id}/assignments/{a_off_id}/accessibility/queue_scan", {}, "teacher_pid"),
    ("queue_scan first enqueue", "POST", "/api/v1/courses/{c_on_id}/assignments/{a_queue_id}/accessibility/queue_scan", {}, "teacher_pid"),
    ("queue_scan idempotent second", "POST", "/api/v1/courses/{c_on_id}/assignments/{a_queue_id}/accessibility/queue_scan", {}, "teacher_pid"),
]
mask = {"id", "resource_updated_at"}
