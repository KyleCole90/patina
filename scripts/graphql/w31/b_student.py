"""audit-b student assignment pages and learning mastery tray."""
exec(open(__file__.replace("b_student.py", "b_common.py")).read())
CASES = []
C, A, SUB, PR = str(S["course"]), str(S["assignment"]), str(S["submission"]), str(S["pr_assignment"])
s1 = str(S["student_id"])
for f, d in forms("GetStudentAssignment"):
    v = {"assignmentLid": A, "submissionID": SUB}
    CASES += sweep(f"student-assignment-{f}", d, v)
    CASES += bad_ids(f"student-assignment-{f}", d, v, "submissionID", "Submission", ST)
    CASES += bad_ids(f"student-assignment-{f}", d, v, "assignmentLid", "Assignment", ST)
for f, d in forms("GetStudentAssignmentWithReviewerSubmission"):
    v = {"assignmentLid": PR, "submissionID": str(S["pr_sub1"]), "reviewerSubmissionID": str(S["pr_sub2"])}
    CASES += sweep(f"reviewer-{f}", d, v)
for f, d in forms("GetStudentSubmissionComments"):
    v = {"submissionId": SUB, "submissionAttempt": 1}
    CASES += sweep(f"comments-{f}", d, v)
    CASES += [(f"comments-{f}-peer", d, {**v, "peerReview": True}, ST), (f"comments-{f}-cursor", d, {**v, "cursor": "MQ"}, ST),
              (f"comments-{f}-attempt0", d, {**v, "submissionAttempt": 0}, ST)]
for f, d in forms("NextSubmission"):
    CASES += sweep(f"next-{f}", d, {"submissionID": SUB})
for f, d in forms("GetUserGroups"):
    CASES += sweep(f"user-groups-{f}", d, {"userID": s1})
for f, d in forms("ExternalTools"):
    CASES += sweep(f"external-tools-{f}", d, {"courseID": C})
for f, d in forms("GetCourseProficiencyRatings"):
    CASES += sweep(f"prof-ratings-{f}", d, {"courseID": C})
for f, d in forms("GetSubmissionForComments"):
    v = {"assignmentId": A, "userId": s1}
    CASES += sweep(f"lmgb-comments-{f}", d, v)
    CASES += bad_ids(f"lmgb-comments-{f}", d, v, "userId", "User")
    CASES += bad_ids(f"lmgb-comments-{f}", d, v, "assignmentId", "Assignment")
for f, d in forms("GetStudentAssignmentLoggedOut"):
    CASES += sweep(f"logged-out-{f}", d, {"assignmentLid": A}, [("anon", None), ("student", ST)])
m = lambda n: UI(n, "apollo")
writes = [
    ("draft", m("CreateSubmissionDraft"), {"id": SUB, "activeSubmissionType": "online_text_entry", "attempt": 1, "body": "<p>draft</p>"}),
    ("draft-badtype", m("CreateSubmissionDraft"), {"id": SUB, "activeSubmissionType": "online_upload", "attempt": 1, "fileIds": ["999999"]}),
    ("draft-delete", m("DeleteSubmissionDraft"), {"submissionId": SUB}),
    ("comment", m("CreateStudentSubmissionComment"), {"id": SUB, "submissionAttempt": 1, "comment": "w31 student"}),
    ("comment-attempt9", m("CreateStudentSubmissionComment"), {"id": SUB, "submissionAttempt": 9, "comment": "x"}),
    ("mark-read", m("MarkSubmissionCommentsRead"), {"commentIds": ["1"], "submissionId": SUB}),
]
for label, d, wv in writes:
    for w, pid in [("student", ST), ("teacher", T), ("observer", S["observer_pid"]), ("outsider", S["outsider_pid"])]:
        CASES.append((f"{label}-{w}", d, wv, pid, "w"))
CASES += empties(["GetStudentAssignment", "GetStudentSubmissionComments", "NextSubmission", "GetSubmissionForComments", "CreateSubmissionDraft"])
