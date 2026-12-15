"""Run with w22/probe.py after w26/seed.rb and both slot fakes."""
import base64

CASES = []
relay = base64.b64encode(f"Submission-{S['sub']}".encode()).decode()
for label, file, doc, variables, pid in [
    ("gradebook", "grading", "GRADEBOOK_SUBMISSION_COMMENTS", dict(courseId=S["course"], submissionId=S["sub"]), S["teacher_pid"]),
    ("student", "grading", "STUDENT_SUBMISSION_COMMENTS_APOLLO", dict(submissionId=relay, submissionAttempt=1), S["student_pid"]),
    ("comment", "wave6", "CREATE_STUDENT_SUBMISSION_COMMENT_PLAIN", dict(id=relay, submissionAttempt=1, comment="Hello", mediaObjectId="e_ready", mediaObjectType="video"), S["student_pid"]),
    ("messages", "inbox_outcomes", "GET_CONVERSATION_MESSAGES_PLAIN", dict(conversationID=S["conv"]), S["teacher_pid"]),
    ("reply", "w12_inbox", "ADD_MESSAGE", dict(conversationId=S["conv"], recipients=[str(S["student_id"])], body="reply", mediaCommentId="e_ready", mediaCommentType="video"), S["teacher_pid"]),
    ("stats", "reads", "GET_COURSE_ALIGNMENT_STATS", dict(id=S["course"]), S["teacher_pid"]),
    ("alignments", "reads", "SEARCH_OUTCOME_ALIGNMENTS", dict(id=S["og"], outcomesContextId=S["course"], outcomesContextType="Course"), S["teacher_pid"]),
]:
    for suffix, who in [("", pid), ("-denied", S["outsider_pid"]), ("-out", None)]:
        CASES.append((label + suffix, "ops_" + file + ".rs", "DOC_" + doc, variables, who, "w"))
    if label == "alignments":
        for filt in ("WITH_ALIGNMENTS", "NO_ALIGNMENTS"):
            CASES.append((filt, "ops_reads.rs", "DOC_" + doc, dict(variables, searchFilter=filt), pid, "w"))
    if label == "student":
        for entry in ("e_dl", "e_none", "e_err"):
            CASES.append((entry, "ops_grading.rs", "DOC_" + doc, variables, pid, "w",
                          f"UPDATE media_objects SET media_id='{entry}' WHERE id={S['media']}; UPDATE submission_comments SET media_comment_id='{entry}' WHERE submission_id={S['sub']};"))
