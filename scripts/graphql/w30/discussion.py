"""Discussion topic page documents: student filter, entries by student,
SpeedGrader discussion submissions, and the two topic mutations."""
CASES = []
T, G = str(S["topic"]), str(S["graded_topic"])
who = [("teacher", S["teacher_pid"]), ("student", S["student_pid"]), ("outsider", S["outsider_pid"]), ("anon", None)]
for form in ("plain", "apollo"):
    d = UI("GetStudentDiscussionQuery", form)
    for w, pid in who:
        CASES.append((f"student-filter-{form}-{w}", d, {"discussionID": T, "perPage": 20, "userSearchId": str(S["student_id"])}, pid))
    CASES.append((f"student-filter-{form}-nouser", d, {"discussionID": T, "perPage": 1}, S["teacher_pid"]))
    CASES.append((f"student-filter-{form}-page1", d, {"discussionID": T, "perPage": 1, "userSearchId": str(S["student_id"])}, S["teacher_pid"]))
    CASES.append((f"student-filter-{form}-graded", d, {"discussionID": G, "perPage": 5, "userSearchId": str(S["student_id"])}, S["teacher_pid"]))
    CASES.append((f"student-filter-{form}-missing", d, {"discussionID": "999999", "perPage": 5}, S["teacher_pid"]))
    d = UI("GetDiscussionEntriesByStudentQuery", form)
    for w, pid in who:
        CASES.append((f"by-student-{form}-{w}", d, {"discussionID": T, "userSearchId": str(S["student_id"])}, pid))
    CASES.append((f"by-student-{form}-s2", d, {"discussionID": T, "userSearchId": str(S["student2_id"])}, S["teacher_pid"]))
    CASES.append((f"by-student-{form}-graded", d, {"discussionID": G, "userSearchId": str(S["student_id"])}, S["teacher_pid"]))
    d = UI("GetSubmissionByAssignmentQuery", form)
    for w, pid in who:
        CASES.append((f"subs-{form}-{w}", d, {"assignmentId": str(S["graded_assignment"])}, pid))
    CASES.append((f"subs-{form}-plain-asg", d, {"assignmentId": str(S["assignment"])}, S["teacher_pid"]))
    CASES.append((f"subs-{form}-missing", d, {"assignmentId": "999999"}, S["teacher_pid"]))
d = UI("updateDiscussionTopic", "apollo")
for w, pid in who:
    CASES.append((f"udt-unpublish-{w}", d, {"discussionTopicId": T, "published": False}, pid, "w"))
CASES.append(("udt-lock", d, {"discussionTopicId": T, "locked": True}, S["teacher_pid"], "w"))
CASES.append(("udt-publish-graded", d, {"discussionTopicId": G, "published": True}, S["teacher_pid"], "w"))
CASES.append(("udt-missing", d, {"discussionTopicId": "999999", "locked": False}, S["teacher_pid"], "w"))
d = UI("UpdateDiscussionReadState", "apollo")
for w, pid in who:
    CASES.append((f"read-state-{w}", d, {"discussionTopicId": T, "read": True}, pid, "w"))
CASES.append(("read-state-unread", d, {"discussionTopicId": T, "read": False}, S["student_pid"], "w"))
CASES.append(("read-state-graded", d, {"discussionTopicId": G, "read": True}, S["student2_pid"], "w"))

# empty variables: Rails' variable errors (the cp29 sweep's replay)
for _k in ['GetDiscussionEntriesByStudentQuery:apollo', 'GetDiscussionEntriesByStudentQuery:plain', 'GetStudentDiscussionQuery:plain', 'GetSubmissionByAssignmentQuery:apollo', 'GetSubmissionByAssignmentQuery:plain', 'UpdateDiscussionReadState:apollo', 'updateDiscussionTopic:apollo']:
    _p = _k.split(':', 2)
    CASES.append((f"empty-{_k}", UI(*_p), {}, S["teacher_pid"], "w"))
