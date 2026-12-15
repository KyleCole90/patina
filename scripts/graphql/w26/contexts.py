"""Context associations that are absent from the standard UI fixtures."""
CASES = []
inbox = "ops_inbox_outcomes.rs"
for kind, cid in [("User", S["student_id"]), ("Group", S["group_id"]), ("Bogus", 99999999)]:
    for label, doc, variables, table, row in [
        ("messages", "GET_CONVERSATION_MESSAGES_PLAIN", dict(conversationID=S["conv"]), "conversations", S["conv"]),
        ("rubric", "RUBRIC_PREVIEW_PLAIN", dict(id="1"), "rubrics", 1),
        ("group", "OUTCOMES_CHILD_GROUPS_PLAIN", dict(id=str(S["og"]), type="LearningOutcomeGroup"), "learning_outcome_groups", S["og"]),
    ]:
        for role in ("teacher", "outsider"):
            CASES.append((f"{label}-{kind}-{role}", inbox, "DOC_" + doc, variables, S[role + "_pid"], "w",
                          f"UPDATE {table} SET context_type='{kind}', context_id={cid} WHERE id={row}"))
for label, tid, sql in [
    ("group-orphan", S["gtopic"], f"UPDATE groups SET context_id=99999999 WHERE id={S['group_id']}"),
    ("group-type", S["gtopic"], f"UPDATE groups SET context_type='User',context_id={S['student_id']} WHERE id={S['group_id']}"),
    ("topic-type", S["u1"], f"UPDATE discussion_topics SET context_type='User',context_id={S['student_id']} WHERE id={S['u1']}"),
    ("topic-bogus", S["u1"], f"UPDATE discussion_topics SET context_type='Bogus',context_id=99999999 WHERE id={S['u1']}"),
]:
    for role in ("teacher", "outsider", None):
        CASES.append((f"{label}-{role}", "ops_discussions.rs", "DOC_GET_STUDENT_ENTRIES_PLAIN",
                      dict(discussionID=str(tid), perPage=10, discussionPageAmount=5),
                      role and S[role + "_pid"], "w", sql))
