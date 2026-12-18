"""audit-b rubrics: course rubric lists, rubric reads, archive, self assessment."""
exec(open(__file__.replace("b_rubrics.py", "b_common.py")).read())
CASES = []
C, A, RB, AR = str(S["course"]), str(S["assignment"]), str(S["rubric"]), str(S["account_rubric"])
cr, rq = UI("CourseRubricsQuery"), UI("RubricQuery")
CASES += sweep("course-rubrics", cr, {"courseId": C})
CASES += bad_ids("course-rubrics", cr, {"courseId": C}, "courseId", "Course")
CASES += [("course-rubrics-page", cr, {"courseId": C, "after": "MQ"}, T),
          ("course-rubrics-badcursor", cr, {"courseId": C, "after": "zz"}, T)]
CASES += sweep("rubric", rq, {"id": RB})
CASES += sweep("rubric-account", rq, {"id": AR}, [("admin", AD), ("teacher", T)])
CASES += bad_ids("rubric", rq, {"id": RB}, "id", "Rubric")
sc = UI("SharedCourseRubricQuery")
CASES += sweep("shared-course", sc, {"courseId": C, "rubricId": RB})
CASES += bad_ids("shared-course", sc, {"courseId": C, "rubricId": RB}, "rubricId", "Rubric")
CASES += [("shared-course-acct-rubric", sc, {"courseId": C, "rubricId": AR}, T)]
ss = UI("GetAssignmentRubricSelfAssessmentSettings")
CASES += sweep("selfassess-settings", ss, {"assignmentId": A})
CASES += bad_ids("selfassess-settings", ss, {"assignmentId": A}, "assignmentId", "Assignment")
ra = UI("GetAssignmentRubricAssessments")
CASES += sweep("rubric-assessments", ra, {"assignmentId": A})
CASES += bad_ids("rubric-assessments", ra, {"assignmentId": A}, "assignmentId", "Assignment")
CASES += [("rubric-assessments-norubric", ra, {"assignmentId": str(S["assignment2"])}, T)]
for f, gr in forms("GetRubric"):
    v = {"assignmentLid": A, "submissionID": str(S["submission"]), "courseID": C, "submissionAttempt": 1}
    CASES += sweep(f"get-rubric-{f}", gr, v)
    CASES += bad_ids(f"get-rubric-{f}", gr, v, "submissionID", "Submission", ST)
    CASES += [(f"get-rubric-{f}-attempt0", gr, {**v, "submissionAttempt": 0}, ST),
              (f"get-rubric-{f}-attempt9", gr, {**v, "submissionAttempt": 9}, ST)]
ua, sr = UI("UpdateRubricArchivedState"), UI("SetRubricSelfAssessment")
for w, pid in ROLES:
    CASES.append((f"archive-{w}", ua, {"id": RB, "archived": True}, pid, "w"))
    CASES.append((f"selfassess-{w}", sr, {"assignmentId": A, "enabled": True}, pid, "w"))
CASES += [("archive-acct-admin", ua, {"id": AR, "archived": True}, AD, "w"),
          ("unarchive", ua, {"id": RB, "archived": False}, T, "w", f"UPDATE rubrics SET workflow_state='archived' WHERE id={RB};"),
          ("archive-garbage", ua, {"id": "x!", "archived": True}, T, "w"),
          ("archive-missing", ua, {"id": "999999", "archived": True}, T, "w"),
          ("selfassess-off", sr, {"assignmentId": A, "enabled": False}, T, "w"),
          ("selfassess-norubric", sr, {"assignmentId": str(S["assignment2"]), "enabled": True}, T, "w"),
          ("selfassess-garbage", sr, {"assignmentId": "x!", "enabled": True}, T, "w")]
CASES += empties(["CourseRubricsQuery", "RubricQuery", "UpdateRubricArchivedState", "SharedCourseRubricQuery",
                  "GetAssignmentRubricSelfAssessmentSettings", "SetRubricSelfAssessment", "GetAssignmentRubricAssessments", "GetRubric"])
