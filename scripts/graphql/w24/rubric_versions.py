"""Rubric assessments for an earlier attempt come from versions (wave 24)."""
from base64 import urlsafe_b64encode
CASES = []
F = "ops_grading.rs"
sub = S["rv_submission"]
relay = urlsafe_b64encode(f"Submission-{sub}".encode()).decode().rstrip("=")
for role in ("teacher", "student", "outsider"):
    for attempt in (0, 1, 2, 3):
        for doc in ("DOC_GET_RUBRIC_PLAIN", "DOC_GET_RUBRIC_APOLLO"):
            CASES.append((f"rubric-{doc[-5:]}-{role}-{attempt}", F, doc,
                          dict(assignmentLid=str(S["rv_assignment"]), submissionID=relay, courseID=str(S["course"]),
                               submissionAttempt=attempt), S.get(role + "_pid"), "w"))
    CASES.append((f"reviewer-{role}", F, "DOC_REVIEWER_SUBMISSION_PLAIN",
                  dict(assignmentId=str(S["rv_assignment"]), userId=str(S["student_id"])), S.get(role + "_pid"), "w"))
att = S["rv_attachment"]
for label, sql in (
    ("open", ""),
    ("locked", f"UPDATE attachments SET locked=true WHERE id={att}"),
    ("hidden", f"UPDATE attachments SET file_state='hidden' WHERE id={att}"),
    ("unlock-later", f"UPDATE attachments SET unlock_at='2030-01-01' WHERE id={att}"),
    ("lock-past", f"UPDATE attachments SET lock_at='2020-01-01' WHERE id={att}"),
):
    for role in ("teacher", "student"):
        for doc in ("DOC_STUDENT_SUBMISSION_COMMENTS_PLAIN", "DOC_STUDENT_SUBMISSION_COMMENTS_APOLLO"):
            CASES.append((f"comment-att-{label}-{role}-{doc[-5:]}", F, doc,
                          dict(submissionId=relay, submissionAttempt=2), S.get(role + "_pid"), "w", sql))
pra = S["pr_assignment"]
import datetime
soon = (datetime.datetime.utcnow() + datetime.timedelta(minutes=30)).strftime("%Y-%m-%d %H:%M:%S")
mod = S["pr_module"]
for label, sql in (
    ("open", ""),
    ("blank", f"UPDATE assignments SET description='  ' WHERE id={pra}"),
    ("unlock-later", f"UPDATE assignments SET unlock_at='2030-01-01' WHERE id={pra}"),
    ("unlock-soon", f"UPDATE assignments SET unlock_at='{soon}' WHERE id={pra}"),
    ("lock-past", f"UPDATE assignments SET lock_at='2020-01-01' WHERE id={pra}"),
    ("module-locked", f"UPDATE context_modules SET unlock_at='2030-01-01' WHERE id={mod}; UPDATE assignments SET could_be_locked=true WHERE id={pra}"),
    ("discussion-type", f"UPDATE assignments SET submission_types='discussion_topic' WHERE id={pra}"),
):
    for role in ("teacher", "student", "outsider"):
        for doc in ("DOC_PEER_REVIEW_ASSIGNMENT_PLAIN", "DOC_PEER_REVIEW_ASSIGNMENT_APOLLO"):
            CASES.append((f"pr-desc-{label}-{role}-{doc[-5:]}", F, doc,
                          dict(assignmentId=str(pra), userId=str(S["student_id"])), S.get(role + "_pid"), "w", sql))
