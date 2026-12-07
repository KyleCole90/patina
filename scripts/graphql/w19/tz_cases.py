T = json.load(open("/scratch/wave19-leftovers/graphql-e/tz/seed.json"))
CASES = [
  ("gbstudent denver", "ops_grading.rs", "DOC_GRADEBOOK_STUDENT", {"courseId": str(S["course"]), "userId": str(S["student_id"])}, T["denver_pid"]),
  ("gbstudent utc", "ops_grading.rs", "DOC_GRADEBOOK_STUDENT", {"courseId": str(S["course"]), "userId": str(S["student_id"])}, S["teacher_pid"]),
]
# ops whose user/account-zone guard w19 dropped: the Denver teacher's view
D = T["denver_pid"]; c, a, sub, st = str(S["course"]), str(S["assignment"]), str(S["submission"]), str(S["student_id"])
CASES += [
  ("getassignments denver", "ops_reads.rs", "DOC_GET_ASSIGNMENTS", {"courseID": c, "studentId": st}, D),
  ("progressoverview denver", "ops_reads.rs", "DOC_GET_PROGRESS_OVERVIEW", {"courseIds": [c]}, D),
  ("studentassignment denver", "ops_reads.rs", "DOC_GET_STUDENT_ASSIGNMENT", {"assignmentLid": a, "submissionID": sub}, D),
  ("viewable denver", "ops_reads.rs", "DOC_VIEWABLE_SUBMISSIONS", {"userID": st}, D),
  ("inboxcomments denver", "ops_reads.rs", "DOC_INBOX_SUBMISSION_COMMENTS", {"submissionID": sub}, D),
  ("conversations denver", "ops_inbox_outcomes.rs", "DOC_GET_CONVERSATIONS_PLAIN", {"userID": str(T["denver_id"]), "filter": [], "scope": ""}, D),
]
# the same ops as the student, once tz_set.rb has put the fixture users in a zone
CASES += [
  ("getassignments student", "ops_reads.rs", "DOC_GET_ASSIGNMENTS", {"courseID": c, "studentId": st}, S["student_pid"]),
  ("studentassignment student", "ops_reads.rs", "DOC_GET_STUDENT_ASSIGNMENT", {"assignmentLid": a, "submissionID": sub}, S["student_pid"]),
  ("viewable student", "ops_reads.rs", "DOC_VIEWABLE_SUBMISSIONS", {"userID": st, "sort": "desc"}, S["student_pid"]),
  ("inboxcomments student", "ops_reads.rs", "DOC_INBOX_SUBMISSION_COMMENTS", {"submissionID": sub, "sort": "desc"}, S["student_pid"]),
  ("progressoverview student", "ops_reads.rs", "DOC_GET_PROGRESS_OVERVIEW", {"courseIds": [c]}, S["student_pid"]),
  ("conversations student", "ops_inbox_outcomes.rs", "DOC_GET_CONVERSATIONS_PLAIN", {"userID": st, "filter": [], "scope": ""}, S["student_pid"]),
]
