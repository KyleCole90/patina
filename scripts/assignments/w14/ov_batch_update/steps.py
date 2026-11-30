U = "/api/v1/courses/{course}/assignments/overrides.json"
day = "2031-05-06T07:00:00Z"
steps = [
    ("no override id", "PUT", U, {"assignment_overrides": [{"assignment_id": "{a}", "title": "foo"}]}, "teacher"),
    ("student 403", "PUT", U, {"assignment_overrides": {"{a}": [{"id": "{a1}", "due_at": day}]}}, "student"),
    ("ids not present", "PUT", U, {"assignment_overrides": [{"assignment_id": "{a}", "title": "foo"}, {"title": "bar", "id": "{b1}", "due_at": "foo"}]}, "teacher"),
    ("invalid due_at", "PUT", U, {"assignment_overrides": [{"assignment_id": "{a}", "id": "{a1}", "due_at": "foo"}]}, "teacher"),
    ("not found", "PUT", U, {"assignment_overrides": [{"assignment_id": "{c}", "id": "{c1}", "title": "foo"}, {"assignment_id": "{b}", "id": "{b2}", "title": "bar"}]}, "teacher"),
    ("mismatched assignment", "PUT", U, {"assignment_overrides": [{"assignment_id": "{a}", "id": "{b1}", "title": "foo"}]}, "teacher"),
    ("too long", "PUT", U, {"assignment_overrides": [{"assignment_id": "{b}", "id": "{b1}", "due_at": day}, {"assignment_id": "{a}", "id": "{a3}", "title": "a" * 510}, {"assignment_id": "{a}", "id": "{a3}", "title": "b" * 300}]}, "teacher"),
    ("adhoc title", "PUT", U, {"assignment_overrides": [{"assignment_id": "{a}", "id": "{a3}", "title": "Renamed adhoc", "due_at": day}]}, "teacher"),
    ("success", "PUT", U, {"assignment_overrides": [{"assignment_id": "{a}", "id": "{a1}", "due_at": day}, {"assignment_id": "{b}", "id": "{b1}", "unlock_at": day},
                                                    {"assignment_id": "{a}", "id": "{a2}", "lock_at": day}]}, "teacher"),
    ("adhoc ruby time", "PUT", U, {"assignment_overrides": [{"assignment_id": "{a}", "id": "{a3}", "due_at": "2031-06-07 17:00:00 UTC"}, {"assignment_id": "{b}", "id": "{b1}", "unlock_at": "2031-06-07 17:00:00 UTC"}]}, "teacher"),
    ("retrieve", "GET", "/api/v1/courses/{course}/assignments/overrides.json?assignment_overrides[][id]={a1}&assignment_overrides[][assignment_id]={a}"
                        "&assignment_overrides[][id]={b1}&assignment_overrides[][assignment_id]={b}&assignment_overrides[][id]={a2}&assignment_overrides[][assignment_id]={a}", None, "teacher"),
]
steps[7:7] = [
    ("too long then short same id", "PUT", U, {"assignment_overrides": [{"assignment_id": "{a}", "id": "{a3}", "title": "a" * 300}, {"assignment_id": "{a}", "id": "{a3}", "title": "short"}]}, "teacher"),
    ("two invalid ids", "PUT", U, {"assignment_overrides": [{"assignment_id": "{b}", "id": "{b1}", "title": "x" * 256}, {"assignment_id": "{a}", "id": "{a3}", "title": "y" * 400}]}, "teacher"),
]
