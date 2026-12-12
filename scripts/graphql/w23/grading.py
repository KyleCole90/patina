"""Students with visibility, submission history, comment permissions and paging."""
from base64 import urlsafe_b64encode

CASES = []
file = "ops_grading.rs"
sid = str(S["submission"])
relay = urlsafe_b64encode(f"Submission-{sid}".encode()).decode().rstrip("=")
course = str(S["modules_course"])
t = S["teacher_pid"]
a = S["individual"]
ov = S["override"]
roles = ("teacher", "student", "observer", "outsider", "logged-out")
for role in roles:
    CASES.append(("assigned-" + role, file, "DOC_ASSIGNED_STUDENTS_APOLLO",
                  dict(assignmentId=str(a)), S.get(role + "_pid"), "w"))
for key, clause in (("assignment", f"assignment_id={a}"),
                    ("module", f"assignment_id=NULL,context_module_id={S['graded_module']}"),
                    ("unassign", f"assignment_id={a},unassign_item=true")):
    sql = f"UPDATE assignment_overrides SET {clause} WHERE id={ov}"
    CASES.append(("visible-" + key, file, "DOC_ASSIGNED_STUDENTS_PLAIN", dict(assignmentId=str(a)), t, "w", sql))
for key, changes in (("moderated", ""), ("hidden", f"UPDATE submission_comments SET hidden=true WHERE submission_id={sid}"),
                     ("unposted", f"UPDATE submissions SET posted_at=NULL WHERE id={sid}"),
                     ("regular", f"UPDATE assignments SET moderated_grading=false WHERE id={S['feedback']}")):
    for role in roles if key == "moderated" else roles[:3]:
        for doc, variables in (("GRADEBOOK_SUBMISSION_COMMENTS", dict(courseId=course, submissionId=sid)),
                               ("STUDENT_SUBMISSION_COMMENTS_APOLLO", dict(submissionId=relay, submissionAttempt=2))):
            CASES.append((doc + "-" + key + "-" + role, file, "DOC_" + doc, variables, S.get(role + "_pid"), "w", changes))
for role in roles:
    CASES.append(("history-" + role, file, "DOC_NEXT_SUBMISSION_APOLLO",
                  dict(submissionID=relay), S.get(role + "_pid"), "w"))
for doc in ("GRADEBOOK_STUDENT", "GRADEBOOK_SUBMISSIONS"):
    for offset in (0, 1, 100, 150):
        variables = dict(courseId=course)
        if offset:
            variables["cursor"] = urlsafe_b64encode(str(offset).encode()).decode().rstrip("=")
        if doc == "GRADEBOOK_STUDENT":
            variables["userId"] = str(S["student_id"])
        CASES.append((doc + "-moderated-" + str(offset), file, "DOC_" + doc, variables, t, "w"))
