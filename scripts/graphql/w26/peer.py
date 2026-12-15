"""Peer-review edge cases using w25/seed_pr.rb."""
CASES = []
a, sub = S["pr_files"], S["pr_files_sub"]
for label, sql in [
    ("missing", f"UPDATE submissions SET attachment_ids='999999999' WHERE id={sub}"),
    ("anonymous", f"UPDATE assignments SET anonymous_peer_reviews=true WHERE id={a}; UPDATE submissions SET anonymous_id=NULL WHERE id={sub}"),
    ("linked", f"UPDATE assignments SET description='Description',submission_types='discussion_topic' WHERE id={a}; UPDATE discussion_topics SET assignment_id={a},could_be_locked=true WHERE id={S['u1']}"),
    ("instfs", f"UPDATE attachments SET instfs_uuid='slot7-thumb' WHERE id={S['pr_png']}"),
    *[(kind, f"UPDATE assignments SET description='Description',submission_types='{kind}' WHERE id={a}") for kind in ("discussion_topic", "wiki_page", "online_quiz")],
]:
    for role in ("reviewer", "teacher", "outsider"):
        CASES.append((label + "-" + role, "ops_grading.rs", "DOC_PEER_REVIEW_ASSIGNMENT_APOLLO",
                      dict(assignmentId=str(a), userId=str(S["student_id"])), S[role + "_pid"], "w", sql))
