"""Discussion Mention broadcasts on CreateDiscussionEntry (wave 24)."""
CASES = []
F = "ops_wave7.rs"
def span(uid, name):
    return f'<span class="mceNonEditable mention" data-mention="{uid}">@{name}</span>'
t, m, d, o = S["teacher_pid"], S["mentionee"], S["daily"], S["outsider_user"]
teacher_uid = 0  # filled by the seed's teacher via pseudonym; mention by id below
ROOT = "UPDATE accounts SET allowed_services='+avatars' WHERE id=(SELECT root_account_id FROM courses WHERE id=%d);" % S["course"]
EMAIL = ("UPDATE accounts SET settings=E'---\\n:author_email_in_notifications: true\\n' "
         "WHERE id=(SELECT root_account_id FROM courses WHERE id=%d);" % S["course"])
for label, topic, pid, ids, pre in (
    ("student-two", "mention_topic", S["student_pid"], [m, S["student_id"]], ""),
    ("student-daily-outsider", "mention_topic", S["student_pid"], [d, o], ""),
    ("teacher-self", "mention_topic", t, [m, S["student_id"]], ""),
    ("anon", "anon_topic", S["student_pid"], [m], ""),
    ("avatars", "mention_topic", S["student_pid"], [m], ROOT),
    ("email", "mention_topic", S["student_pid"], [m, d], EMAIL),
    ("missing-user", "mention_topic", S["student_pid"], [999999999], ""),
):
    msg = "<p>hello " + " ".join(span(u, "x") for u in ids) + " there</p>"
    CASES.append(("mention-" + label, F, "DOC_CREATE_ENTRY_PLAIN",
                  dict(discussionTopicId=str(S[topic]), message=msg), pid, "w", pre, "CreateDiscussionEntry"))
