D = "/api/v1/courses/{course_id}/discussion_topics/{%s}/date_details"
def ov(**kw):
    o = {"due_at": None, "reply_to_topic_due_at": None, "required_replies_due_at": None, "unlock_at": None, "lock_at": None, "unassign_item": False}
    o.update(kw); return o
def body(overrides):
    return {"due_at": None, "unlock_at": None, "lock_at": None, "reply_to_topic_due_at": None, "required_replies_due_at": None,
            "only_visible_to_overrides": False, "assignment_overrides": overrides}
steps = [
    ("diff tag card", "PUT", D % "ct2_id", body([ov(group_id="{dtag_id}", unlock_at="2022-12-31T23:59:00Z", reply_to_topic_due_at="2031-02-01T10:00:00Z")]), "teacher_pid"),
    ("student refused convert", "PUT", (D % "ct2_id") + "/convert_tag_overrides", None, "s1_pid"),
    ("convert", "PUT", (D % "ct2_id") + "/convert_tag_overrides", None, "teacher_pid"),
    ("get ct2", "GET", D % "ct2_id", None, "teacher_pid"),
    ("convert again (none left)", "PUT", (D % "ct2_id") + "/convert_tag_overrides", None, "teacher_pid"),
]
mask = {"id", "parent_override_id", "assignment_id"}
sort = {"overrides": "title", "sub_assignment_overrides": "title", "checkpoints": "tag", "sub_assignment_due_dates": "sub_assignment_tag"}
