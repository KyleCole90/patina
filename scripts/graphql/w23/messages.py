"""Conversation message reads, resubscription and labels."""
CASES = []
file = "ops_inbox_outcomes.rs"
conversation, other = map(str, S["conversations"])


def case(name, doc, args, role="student", sql=""):
    CASES.append((name, file, "DOC_" + doc, args, S.get(role + "_pid"), "w", sql))


for role in ("teacher", "student", "outsider", "logged-out"):
    case("read-" + role, "GET_CONVERSATION_MESSAGES_APOLLO", dict(conversationID=conversation), role)
    case("subscribe-" + role, "UPDATE_CONVERSATION_PARTICIPANTS_APOLLO",
         dict(conversationIds=[other, conversation], subscribed=True, starred=True), role)
for name, changes in (("state", dict(workflowState="other")), ("empty", dict(workflowState="")),
                      ("resub", dict(subscribed=True)), ("state-first", dict(subscribed=True, workflowState="archived")),
                      ("state-last", dict(subscribed=False, workflowState="unread"))):
    case(name, "UPDATE_CONVERSATION_PARTICIPANTS_PLAIN", dict(conversationIds=[conversation], **changes))
case("locked", "GET_CONVERSATION_MESSAGES_PLAIN", dict(conversationID=conversation),
     sql=f"UPDATE attachments SET locked=true WHERE id={S['message_attachment']}")
for name, media_id in (("missing", "m-absent"), ("media", S["media_comment"])):
    case(name, "GET_CONVERSATION_MESSAGES_PLAIN", dict(conversationID=conversation),
         sql=f"UPDATE conversation_messages SET has_media_objects=true, media_comment_id='{media_id}' WHERE id={S['message']}")
for name, cutoff in (("basic", "20270101"), ("invalid", "abc"), ("before", "2026-01-01"), ("none", None)):
    case(name, "REPLY_CONVERSATION_APOLLO", dict(conversationID=conversation, createdBefore=cutoff))
for name, labels in (("strings", "['Work', 'School']"), ("scalar", "plain"), ("nil", "[null]"),
                     ("mixed", "\n- 1\n- true\n- false\n- :symbol"), ("hash", "{key: value}")):
    case(name, "GET_USER_INBOX_LABELS_PLAIN", dict(userID=str(S["student_id"])),
         sql=f"UPDATE users SET preferences=$yaml$---\n:inbox_labels: {labels}\n$yaml$ WHERE id={S['student_id']}")
