D = "/api/v1/courses/{course_id}/pages/{%s}/date_details"
noop = {"title": "Mastery Paths", "noop_id": 1, "unlock_at": None, "lock_at": None, "unassign_item": False}
steps = [
    ("student refused", "PUT", D % "p1", {"only_visible_to_overrides": True, "assignment_overrides": [noop]}, "s1_pid"),
    ("tray noop", "PUT", D % "p1", {"only_visible_to_overrides": True, "due_at": None, "unlock_at": None, "lock_at": None,
                                    "assignment_overrides": [noop]}, "teacher_pid"),
    ("edit page noop", "PUT", D % "p2", {"due_at": None, "unlock_at": None, "lock_at": None, "reply_to_topic_due_at": None,
                                         "required_replies_due_at": None, "only_visible_to_overrides": False,
                                         "assignment_overrides": [dict(noop, due_at=None, reply_to_topic_due_at=None, required_replies_due_at=None,
                                                                       peer_review_available_from=None, peer_review_due_at=None, peer_review_available_to=None)]}, "teacher_pid"),
    ("create page noop", "PUT", D % "p3", {"assignment_overrides": [dict(noop, due_at=None)], "only_visible_to_overrides": True}, "teacher_pid"),
    ("show p1", "GET", D % "p1", None, "teacher_pid"),
]
mask = {"id", "assignment_id"}
