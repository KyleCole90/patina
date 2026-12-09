# deleted-topic guards in ops_wave7 (entry and topic participant mutations)
c, t, st = S["course"], S["teacher_pid"], S["student_pid"]
tp = B["topic"]
DEL = f"update discussion_topics set workflow_state='deleted' where id={tp};"
ENTRY = f"(select min(id) from discussion_entries where discussion_topic_id={tp})"
F = "ops_wave7.rs"
CASES = []
eid = B.get("entry1")
for who, pid in (("teacher", t), ("student", st)):
    for k, pre in (("live", ""), ("deleted", DEL)):
        CASES.append((f"ep-read-{k}-{who}", F, "DOC_ENTRY_PARTICIPANT_PLAIN", {"discussionEntryId": str(eid), "read": True}, pid, "w", pre))
        CASES.append((f"ep-rate-{k}-{who}", F, "DOC_ENTRY_PARTICIPANT_PLAIN", {"discussionEntryId": str(eid), "rating": "liked"}, pid, "w", pre))
        CASES.append((f"tp-{k}-{who}", F, "DOC_TOPIC_PARTICIPANT_PLAIN", {"discussionTopicId": str(tp), "expanded": True}, pid, "w", pre))
        CASES.append((f"tp-sort-{k}-{who}", F, "DOC_TOPIC_PARTICIPANT_PLAIN", {"discussionTopicId": str(tp), "sortOrder": "asc"}, pid, "w", pre))
