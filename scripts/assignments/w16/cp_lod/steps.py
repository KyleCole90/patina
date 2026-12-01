D = "/api/v1/courses/{course_id}/discussion_topics/{%s}/date_details"
def ov(**kw):
    o = {"due_at": None, "reply_to_topic_due_at": None, "required_replies_due_at": None, "unlock_at": None, "lock_at": None, "unassign_item": False}
    o.update(kw); return o
def body(rt, rr, overrides, only=False, unlock=None, lock=None):
    b = {"due_at": None, "unlock_at": unlock, "lock_at": lock, "reply_to_topic_due_at": rt, "required_replies_due_at": rr,
         "only_visible_to_overrides": only, "assignment_overrides": overrides}
    if only:
        for k in ("due_at", "unlock_at", "lock_at", "reply_to_topic_due_at", "required_replies_due_at"):
            b.pop(k)
    return b
T0 = "2031-03-10T15:00:00Z"
show_spec = body(T0, "2031-03-18T15:00:00Z", [
    ov(id="{ov_adhoc}", student_ids=["{s1_id}"], reply_to_topic_due_at="2031-03-19T15:00:00Z", required_replies_due_at="2031-03-20T15:00:00Z",
       unlock_at="2031-03-12T15:00:00Z", lock_at="2031-03-25T15:00:00Z"),
    ov(id="{ov_sec}", course_section_id="{sec_id}", reply_to_topic_due_at="2031-03-21T15:00:00Z", required_replies_due_at="2031-03-22T15:00:00Z"),
    ov(id="{ov_grp}", group_id="{gr_id}", reply_to_topic_due_at="2031-03-23T15:00:00Z", required_replies_due_at="2031-03-24T15:00:00Z"),
])
tag_card = body(None, None, [ov(group_id="{dtag_id}", unlock_at="2022-12-31T23:59:00Z")])
G = (D % "ct1_id") + "?include[]=child_override_due_dates"
def drop(o, *keys):
    o = dict(o)
    for k in keys:
        o.pop(k)
    return o
# like the show spec: unset card dates are left out of the JSON
spec_partial = body(T0, "2031-03-18T15:00:00Z", [
    show_spec["assignment_overrides"][0],
    drop(show_spec["assignment_overrides"][1], "unlock_at", "lock_at", "due_at"),
    drop(show_spec["assignment_overrides"][2], "unlock_at", "lock_at", "due_at"),
])
steps = [
    ("student refused", "PUT", D % "ct1_id", show_spec, "s1_pid"),
    ("partial keys update", "PUT", D % "ct1_id", spec_partial, "teacher_pid"),
    ("partial keys get", "GET", D % "ct1_id", None, "teacher_pid"),
    ("show spec update", "PUT", D % "ct1_id", show_spec, "teacher_pid"),
    ("show spec get", "GET", D % "ct1_id", None, "teacher_pid"),
    ("same again (no-op)", "PUT", D % "ct1_id", show_spec, "teacher_pid"),
    ("drop section, keep others", "PUT", D % "ct1_id", body(T0, T0, show_spec["assignment_overrides"][::2]), "teacher_pid"),
    ("get ct1", "GET", D % "ct1_id", None, "teacher_pid"),
    ("new card without unlock key", "PUT", D % "ct2_id", body(None, None, [drop(ov(student_ids=["{s1_id}"], reply_to_topic_due_at=T0), "unlock_at", "required_replies_due_at")]), "teacher_pid"),
    ("get ct2 partial", "GET", D % "ct2_id", None, "teacher_pid"),
    ("diff tag card", "PUT", D % "ct2_id", tag_card, "teacher_pid"),
    ("get ct2", "GET", D % "ct2_id", None, "teacher_pid"),
    ("remove tag card", "PUT", D % "ct2_id", body(None, None, []), "teacher_pid"),
    ("get ct2 again", "GET", D % "ct2_id", None, "teacher_pid"),
    ("adhoc + course + everyone", "PUT", D % "ct3_id", body("2031-04-03T00:00:00Z", "2031-04-04T00:00:00Z", [ov(student_ids=["{s2_id}"], reply_to_topic_due_at=T0, required_replies_due_at=T0, lock_at="2031-06-01T00:00:00Z"), ov(course_id="{course_id}", reply_to_topic_due_at="2031-04-01T12:00:00Z", required_replies_due_at="2031-04-02T00:00:00Z")]), "teacher_pid"),
    ("get ct3", "GET", D % "ct3_id", None, "teacher_pid"),
    ("back to everyone", "PUT", D % "ct3_id", body("2031-05-01T00:00:00Z", None, []), "teacher_pid"),
    ("get ct3 again", "GET", D % "ct3_id", None, "teacher_pid"),
    ("everyone availability (syncs parent)", "PUT", D % "ct3_id", body(T0, T0, [], unlock="2031-01-01T00:00:00Z", lock="2031-09-01T00:00:00Z"), "teacher_pid"),
    ("get ct3 synced", "GET", D % "ct3_id", None, "teacher_pid"),
    ("only visible (parent save, falls back)", "PUT", D % "ct3_id", body(None, None, [ov(student_ids=["{s2_id}"], reply_to_topic_due_at=T0, required_replies_due_at=T0)], only=True), "teacher_pid"),
    ("get ct3 last", "GET", D % "ct3_id", None, "teacher_pid"),
]
mask = {"id", "parent_override_id", "assignment_id"}
sort = {"overrides": "title", "sub_assignment_overrides": "title", "checkpoints": "tag", "sub_assignment_due_dates": "sub_assignment_tag"}
