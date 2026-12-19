"""audit-b grading: individual gradebook reads, grade summary, speedgrader writes, post policies."""
exec(open(__file__.replace("b_grading.py", "b_common.py")).read())
CASES = []
# Rails reads enrollments and submissions unordered: give write cases one heap layout
CLUSTER = ["enrollments", "submissions"]
C, A, SUB = str(S["course"]), str(S["assignment"]), str(S["submission"])
s1 = str(S["student_id"])
for n in ("GradebookEnrollmentsQuery", "GradebookSubmissionsQuery", "GradebookSectionsQuery", "GradebookOutcomesQuery",
          "GradebookAssignmentGroupsQuery", "GradebookAssignmentsQuery"):
    d = UI(n)
    CASES += sweep(n, d, {"courseId": C})
    CASES += bad_ids(n, d, {"courseId": C}, "courseId", "Course")
    CASES += [(f"{n}-cursor", d, {"courseId": C, "cursor": "MQ"}, T), (f"{n}-badcursor", d, {"courseId": C, "cursor": "!!"}, T)]
d = UI("GradebookStudentQuery")
CASES += sweep("gb-student", d, {"courseId": C, "userId": s1})
CASES += bad_ids("gb-student", d, {"courseId": C, "userId": s1}, "userId", "User")
d = UI("GradebookSubmissionCommentsQuery")
CASES += sweep("gb-comments", d, {"courseId": C, "submissionId": SUB})
CASES += bad_ids("gb-comments", d, {"courseId": C, "submissionId": SUB}, "submissionId", "Submission")
d = UI("GetAssignments")
v = {"courseID": C, "studentId": s1}
CASES += sweep("gs-assignments", d, v)
CASES += bad_ids("gs-assignments", d, v, "studentId", "User", ST)
CASES += [("gs-assignments-gp", d, {**v, "gradingPeriodID": "999999"}, ST), ("gs-assignments-after", d, {**v, "after": "MQ"}, ST)]
for f, d in forms("GetGradeSummary"):
    CASES += sweep(f"gs-summary-{f}", d, v)
    CASES += bad_ids(f"gs-summary-{f}", d, v, "courseID", "Course", ST)
CASES += [("gs-summary-other-student", UI("GetGradeSummary"), {**v, "studentId": str(S["student2_id"])}, ST)]
for f, d in forms("StudentContextCard"):
    CASES += sweep(f"context-card-{f}", d, {"courseId": C, "studentId": s1})
    CASES += bad_ids(f"context-card-{f}", d, {"courseId": C, "studentId": s1}, "studentId", "User")
d = UI("GetAssignmentScheduledPost")
CASES += sweep("scheduled-post", d, {"assignmentId": A})
CASES += bad_ids("scheduled-post", d, {"assignmentId": A}, "assignmentId", "Assignment")
d = UI("ObserversForStudents")
CASES += sweep("observers", d, {"courseId": C, "studentIds": [s1]})
CASES += [("observers-all", d, {"courseId": C}, T), ("observers-garbage", d, {"courseId": C, "studentIds": ["x!"]}, T)]
for n in ("SpeedGrader_LtiAssetProcessorsQuery", "SpeedGrader_LtiAssetReportsQuery"):
    d = UI(n)
    v2 = {"assignmentId": A, **({"studentUserId": s1} if "Reports" in n else {})}
    CASES += sweep(n, d, v2)
    CASES += bad_ids(n, d, v2, "assignmentId", "Assignment")
d = UI("LtiAssetReportsForStudent")
CASES += sweep("lti-reports-student", d, {"submissionId": SUB})
d = UI("GetCourseAssignmentsAssetReports")
CASES += sweep("course-asset-reports", d, {"courseID": C, "studentId": s1})
m = lambda n: UI(n, "apollo")
writes = [
    ("post-policy-course", m("SetCoursePostPolicy"), {"courseId": C, "postManually": True}),
    ("post-policy-assignment", m("SetAssignmentPostPolicy"), {"assignmentId": A, "postManually": True}),
    ("post-policy-scheduled", m("SetAssignmentPostPolicy"), {"assignmentId": A, "postManually": True, "postGradesAt": "2026-12-30T00:00:00Z", "postCommentsAt": "2026-12-29T00:00:00Z"}),
    ("post-policy-badtime", m("SetAssignmentPostPolicy"), {"assignmentId": A, "postManually": True, "postGradesAt": "soon"}),
    ("post-grades", m("PostAssignmentGrades"), {"assignmentId": A, "gradedOnly": True}),
    ("hide-grades", m("HideAssignmentGradesForSections"), {"assignmentId": A, "sectionIds": [str(S["section"])]}),
    ("hide-grades-badsection", m("HideAssignmentGradesForSections"), {"assignmentId": A, "sectionIds": ["999999"]}),
    ("bank-create", UI("CreateCommentBankItem"), {"courseId": C, "comment": "w31 new"}),
    ("bank-create-blank", UI("CreateCommentBankItem"), {"courseId": C, "comment": ""}),
    ("bank-update", UI("UpdateCommentBankItem"), {"id": str(S["comment_bank_item"]), "comment": "edited"}),
    ("bank-delete", UI("DeleteCommentBankItem"), {"id": str(S["comment_bank_item"])}),
    ("bank-delete-missing", UI("DeleteCommentBankItem"), {"id": "999999"}),
    ("legacy-bank-create", m("SpeedGraderLegacy_CreateCommentBankItem"), {"courseId": C, "comment": "w31 legacy"}),
    ("sg-settings", UI("UpdateSpeedGraderSettingsPlatformSG"), {"gradeByQuestion": True}),
    ("grade-status-late", UI("updateSubmissionGradeStatus"), {"submissionId": SUB, "latePolicyStatus": "late"}),
    ("grade-status-custom", UI("updateSubmissionGradeStatus"), {"submissionId": SUB, "customGradeStatusId": str(S["custom_status"])}),
    ("grade-status-bad", UI("updateSubmissionGradeStatus"), {"submissionId": SUB, "latePolicyStatus": "bogus"}),
    ("submission-score", m("UpdateSubmissionScore"), {"submissionId": SUB, "score": 7}),
    ("entered-score", m("UpdateSubmissionStudentEnteredScore"), {"submissionId": SUB, "enteredScore": 9.5, "courseID": C}),
    ("read-state", m("UpdateSubmissionsReadState"), {"submissionIds": [SUB], "read": True}),
    ("rubric-read-state", m("UpdateRubricAssessmentReadState"), {"submissionIds": [SUB]}),
    ("override-status", m("SetOverrideStatusMutation"), {"enrollmentId": str(S["enrollment"]), "customGradeStatusId": str(S["custom_status"])}),
    ("override-score", UI("SetOverrideScore"), {"input": {"enrollmentId": str(S["enrollment"]), "overrideScore": 88.5}}),
    ("override-score-nil", UI("SetOverrideScore"), {"input": {"enrollmentId": str(S["enrollment"])}}),
    ("delete-comment-missing", UI("DeleteSubmissionComment"), {"submissionCommentId": "999999"}),
    ("post-draft-missing", UI("PostDraftSubmissionComment"), {"submissionCommentId": "999999"}),
]
for label, d, wv in writes:
    for w, pid in [("teacher", T), ("ta", S["ta_pid"]), ("student", ST), ("admin", AD)]:
        CASES.append((f"{label}-{w}", d, wv, pid, "w"))
q = UI("SpeedGraderLegacy_CommentBankItems", "apollo")
CASES += sweep("bank-items", q, {"userId": str(S["teacher_id"])})
CASES += [("bank-items-q", q, {"userId": str(S["teacher_id"]), "query": "second", "first": 1}, T),
          ("bank-items-after", q, {"userId": str(S["teacher_id"]), "first": 1, "after": "MQ"}, T),
          ("bank-items-other", q, {"userId": str(S["teacher_id"])}, AD)]
q = UI("SpeedGraderLegacy_CommentBankItemsCount", "apollo")
CASES += sweep("bank-count", q, {"userId": str(S["teacher_id"])})
CASES += empties(["GradebookStudentQuery", "GetGradeSummary", "SetCoursePostPolicy", "StudentContextCard", "SetOverrideScore", "UpdateSubmissionScore"])
