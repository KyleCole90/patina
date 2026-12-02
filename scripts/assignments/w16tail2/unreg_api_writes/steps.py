steps = [
    # duplicate
    ("duplicate logged out", "POST", "/api/v1/courses/{course_id}/assignments/{a1_id}/duplicate", {}, None),
    ("duplicate student refused", "POST", "/api/v1/courses/{course_id}/assignments/{a1_id}/duplicate", {}, "s1_pid"),
    ("duplicate deleted 400", "POST", "/api/v1/courses/{course_id}/assignments/{a_del_id}/duplicate", {}, "teacher_pid"),
    ("duplicate missing 400", "POST", "/api/v1/courses/{course_id}/assignments/999999999/duplicate", {}, "teacher_pid"),
    ("duplicate ok", "POST", "/api/v1/courses/{course_id}/assignments/{a1_id}/duplicate", {}, "teacher_pid"),
    # retry_alignment_clone
    ("retry_alignment_clone logged out", "POST", "/api/v1/courses/{course_id}/assignments/{a_fail_id}/retry_alignment_clone", {}, None),
    ("retry_alignment_clone invalid status 400", "POST", "/api/v1/courses/{course_id}/assignments/{a1_id}/retry_alignment_clone", {}, "teacher_pid"),
    ("retry_alignment_clone ok", "POST", "/api/v1/courses/{course_id}/assignments/{a_fail_id}/retry_alignment_clone", {}, "teacher_pid"),
    # bulk_update
    ("bulk_update logged out", "PUT", "/api/v1/courses/{course_id}/assignments/bulk_update", {"_json": [{"id": "{a2_id}", "all_dates": [{"base": True, "due_at": "2031-05-01T15:00:00Z"}]}]}, None),
    ("bulk_update student refused", "PUT", "/api/v1/courses/{course_id}/assignments/bulk_update", {"_json": [{"id": "{a2_id}", "all_dates": [{"base": True, "due_at": "2031-05-01T15:00:00Z"}]}]}, "s1_pid"),
    ("bulk_update bad payload", "PUT", "/api/v1/courses/{course_id}/assignments/bulk_update", {"not": "array"}, "teacher_pid"),
    ("bulk_update ok", "PUT", "/api/v1/courses/{course_id}/assignments/bulk_update", {"_json": [{"id": "{a2_id}", "all_dates": [{"base": True, "due_at": "2031-05-01T15:00:00Z"}]}]}, "teacher_pid"),
]
new_id_paths = [("id",)]
mask = {"submissions_download_url", "html_url", "duplication_started_at", "url", "id"}
