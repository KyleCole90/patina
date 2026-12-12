"""Operation-specific controller hooks surround GraphQL variable coercion."""
CASES = []
topic = str(S["reply_topic"])
for name, subject in (
    ("nil", None), ("bool", True), ("missing", "999999999"),
    ("existing", topic), ("float", float(topic)), ("array", [topic]),
    ("array-empty", []), ("array-missing", [topic, "999999999"]),
    ("array-nil", [None]), ("hash", {"id": topic}), ("hash-empty", {}),
):
    CASES.append((name, "ops_wave7.rs", "DOC_CREATE_ENTRY_PLAIN",
                  dict(discussionTopicId=subject, message=123), S["teacher_pid"],
                  "w", "", "CreateDiscussionEntry"))
