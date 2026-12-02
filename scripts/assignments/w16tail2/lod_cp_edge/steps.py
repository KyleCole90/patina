D = "/api/v1/courses/{course_id}/discussion_topics/{%s}/date_details"
T1 = "2031-03-12T15:00:00Z"
T2 = "2031-03-13T15:00:00Z"

vis_true = {
    "only_visible_to_overrides": True,
    "assignment_overrides": [{
        "student_ids": ["{s1_id}"],
        "reply_to_topic_due_at": T1,
        "required_replies_due_at": T2,
        "unlock_at": None,
        "lock_at": None,
        "unassign_item": False,
    }],
}

vis_false = {
    "only_visible_to_overrides": False,
    "reply_to_topic_due_at": "2031-03-14T15:00:00Z",
    "required_replies_due_at": "2031-03-15T15:00:00Z",
    "unlock_at": None,
    "lock_at": None,
    "assignment_overrides": [],
}

# Course override with missing unlock_at, lock_at, and required_replies_due_at
course_partial = {
    "only_visible_to_overrides": True,
    "assignment_overrides": [
        {"student_ids": ["{s2_id}"], "reply_to_topic_due_at": T1, "required_replies_due_at": T2},
        {"course_id": "{course_id}", "reply_to_topic_due_at": "2031-03-18T15:00:00Z"},
    ],
}

# Everyone with missing unlock_at and lock_at
everyone_partial = {
    "only_visible_to_overrides": False,
    "reply_to_topic_due_at": "2031-03-20T15:00:00Z",
    "assignment_overrides": [],
}

steps = [
    ("logged out refused", "PUT", D % "dt1_id", vis_true, None),
    ("student refused", "PUT", D % "dt1_id", vis_true, "s1_pid"),
    ("parent visibility false->true", "PUT", D % "dt1_id", vis_true, "teacher_pid"),
    ("get dt1 after false->true", "GET", D % "dt1_id", None, "teacher_pid"),
    ("parent visibility true->false", "PUT", D % "dt1_id", vis_false, "teacher_pid"),
    ("get dt1 after true->false", "GET", D % "dt1_id", None, "teacher_pid"),
    ("course override partial keys", "PUT", D % "dt2_id", course_partial, "teacher_pid"),
    ("get dt2 after course partial", "GET", D % "dt2_id", None, "teacher_pid"),
    ("everyone partial keys", "PUT", D % "dt2_id", everyone_partial, "teacher_pid"),
    ("get dt2 after everyone partial", "GET", D % "dt2_id", None, "teacher_pid"),
]
mask = {"id", "parent_override_id", "assignment_id"}
sort = {"overrides": "title", "sub_assignment_overrides": "title", "checkpoints": "tag", "sub_assignment_due_dates": "sub_assignment_tag"}
