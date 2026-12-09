# CreateDiscussionTopic / UpdateDiscussionTopic with an assignment in a
# non-UTC Time.zone: assignment.dueAt prints in the zone.
c, t = S["course"], S["teacher_pid"]
F = "ops_wave10.rs"
DEN = f"update users set time_zone='America/Denver' where id={S['teacher_id']};"
TOK = f"update users set time_zone='Asia/Tokyo' where id={S['teacher_id']};"
CASES = []
for zk, pre in (("utc", ""), ("denver", DEN), ("tokyo", TOK)):
    base = {"contextId": str(c), "contextType": "Course", "title": "gb zone", "message": "m", "published": True}
    CASES.append((f"create-plain-{zk}", F, "DOC_CREATE_TOPIC_PLAIN", base, t, "w", pre))
    CASES.append((f"create-graded-{zk}", F, "DOC_CREATE_TOPIC_PLAIN",
                  dict(base, assignment={"courseId": str(c), "name": "gb zone", "pointsPossible": 10, "dueAt": "2026-06-01T18:30:00Z",
                                         "peerReviews": {"enabled": True, "dueAt": "2026-06-03T01:00:00Z"}}), t, "w", pre))
    CASES.append((f"create-graded-nodue-{zk}", F, "DOC_CREATE_TOPIC_PLAIN",
                  dict(base, assignment={"courseId": str(c), "name": "gb zone", "pointsPossible": 10}), t, "w", pre))
    CASES.append((f"update-graded-{zk}", F, "DOC_UPDATE_TOPIC_APOLLO",
                  {"discussionTopicId": str(B["topic"]), "title": "gb z",
                   "assignment": {"pointsPossible": 5, "dueAt": "2026-06-01T05:00:00Z"}}, t, "w", pre))
