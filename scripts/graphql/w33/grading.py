"""Course grading node projections on the w30 + w31/seed_b snapshot."""
exec(open(__file__.replace("w33/grading.py", "w31/b_common.py")).read())
CLUSTER = ["submissions", "enrollments"]
CASES = []
for label, selection in {
    "assignment": """assignmentsConnection { nodes {
      _id id name position state createdAt updatedAt assignmentType published courseId
      assignmentGroupId parentAssignmentId pointsPossible gradingType submissionTypes
      dueAt lockAt unlockAt postToSis gradeGroupStudentsIndividually groupCategoryId
      omitFromFinalGrade suppressAssignment anonymousInstructorAnnotations anonymousGrading
      onlyVisibleToOverrides importantDates allowedAttempts allowedExtensions gradingStandardId
      gradesPublishedAt gradesPublished hasSubAssignments hasGroupCategory gradeAsGroup
      expectsSubmission expectsExternalSubmission nonDigitalSubmission
      course { _id name } assignmentGroup { _id name } peerReviews { enabled }
      moderatedGrading { enabled } rubricAssessment { assessmentsCount }
    } }""",
    "submission": """submissionsConnection(first: 3) { edges { cursor node {
      _id id userId assignmentId attempt state grade score enteredGrade enteredScore
      gradeHidden posted postedAt submittedAt gradedAt cachedDueDate excused
      gradeMatchesCurrentSubmission gradedAnonymously hideGradeFromStudent submissionStatus
      gradingStatus latePolicyStatus submissionType customGradeStatusId extraAttempts
      assignment { _id name pointsPossible } user { _id name }
    } } pageInfo { endCursor } }""",
    "feedback": """submissionsConnection { nodes {
      commentsConnection { nodes { _id comment htmlComment createdAt draft attempt submissionId read publishable provisional author { _id name } assignment { _id name } course { _id name } } }
      rubricAssessmentsConnection { nodes { _id score assessmentType artifactAttempt updatedAt isCurrentUser user { _id name } } }
      provisionalGradesConnection { nodes { _id grade score final selected scorerAnonymousId } }
    } }""",
    "rubric": """rubricsConnection { nodes { _id id title pointsPossible workflowState
      criteriaCount criteria { _id description points } hidePoints hideScoreTotal
      freeFormCriterionComments buttonDisplay ratingOrder hasRubricAssociations unassessed canUpdateRubric } }""",
    "policy": """postPolicy { _id postManually course { _id name } assignment { _id name } }
      assignmentPostPolicies { nodes { _id postManually course { _id } assignment { _id name } } }""",
    "groups": """assignmentGroups { name assignmentsConnection(first: 2) { nodes { _id name gradingType } } }""",
    "dates": """gradingPeriodsConnection { nodes { _id title startDate endDate closeDate weight
      createdAt updatedAt displayTotals isLast isClosed } }
      quizzesConnection { nodes { _id title type quizType anonymousSubmissions createdAt updatedAt graded published } }""",
}.items():
    for role, pid in ROLES[:-1]:
        CASES.append((f"{label}-{role}", f'{{ course(id: "{S["course"]}") {{ {selection} }} }}', {}, pid))

dates = f"""
INSERT INTO grading_period_groups (id, course_id, root_account_id, workflow_state, weighted, display_totals_for_all_grading_periods, created_at, updated_at)
VALUES (900, {S['course']}, 1, 'active', true, true, '2026-12-01', '2026-12-01');
INSERT INTO grading_periods (grading_period_group_id, root_account_id, workflow_state, title, weight, start_date, end_date, close_date, created_at, updated_at)
VALUES (900, 1, 'active', 'Fall', 30, '2026-09-01', '2026-11-01', '2026-11-03', '2026-12-01', '2026-12-01'),
       (900, 1, 'active', 'Winter', 70, '2026-11-01', '2027-01-01', '2027-01-03', '2026-12-01', '2026-12-01');
INSERT INTO quizzes (context_type, context_id, root_account_id, title, quiz_type, workflow_state, anonymous_submissions, created_at, updated_at)
VALUES ('Course', {S['course']}, 1, 'Quiz', 'assignment', 'available', false, '2026-12-01', '2026-12-01');
"""
CASES += [(name + "-populated", doc, v, pid, "w", dates) for name, doc, v, pid in CASES if name == "dates-teacher"]

# Two provisional graders and a moderator, plus a student with no grader access.
moderated = f"""
UPDATE assignments SET moderated_grading = true, final_grader_id = {S['teacher_id']}, grader_count = 2
WHERE id = {S['assignment']};
INSERT INTO moderation_graders (assignment_id, user_id, anonymous_id, created_at, updated_at)
VALUES ({S['assignment']}, {S['ta_id']}, 'alpha', '2026-12-01', '2026-12-01'),
       ({S['assignment']}, {S['admin_id']}, 'bravo', '2026-12-01', '2026-12-01');
INSERT INTO moderated_grading_provisional_grades (id, submission_id, scorer_id, grade, score, final, created_at, updated_at)
VALUES (901, {S['submission']}, {S['ta_id']}, '7', 7, false, '2026-12-01', '2026-12-01'),
       (902, {S['submission']}, {S['admin_id']}, '8', 8, false, '2026-12-01', '2026-12-01');
INSERT INTO moderated_grading_selections (assignment_id, student_id, selected_provisional_grade_id, created_at, updated_at)
VALUES ({S['assignment']}, {S['student_id']}, 901, '2026-12-01', '2026-12-01');
"""
for role, pid in ROLES[:-1]:
    CASES.append((f"moderated-{role}", f"""{{ submission(id:"{S["submission"]}") {{
        provisionalGradesConnection {{ edges {{ cursor node {{ _id score grade selected final scorerAnonymousId }} }} }}
    }} }}""", {}, pid, "w", moderated))
    CASES.append((f"hidden-{role}", f"""{{ submission(id:"{S["submission"]}") {{
        gradeHidden grade score posted enteredGrade enteredScore hideGradeFromStudent
    }} }}""", {}, pid, "w", f"UPDATE submissions SET posted_at=NULL WHERE id={S['submission']};"))
    CASES.append((f"nested-{role}", f"""{{ assignment(id:"{S["assignment"]}") {{
        submissionsConnection(first:1) {{ edges {{ cursor node {{ _id state grade }} }} pageInfo {{ hasNextPage }} }}
    }} }}""", {}, pid))

    CASES.append((f"anonymous-grading-{role}", f"""{{ submission(id:"{S["submission"]}") {{
        userId user {{ _id name }}
    }} }}""", {}, pid, "w", f"""
        UPDATE assignments SET anonymous_grading=true WHERE id={S['assignment']};
        UPDATE submissions SET posted_at=NULL WHERE id={S['submission']};
    """))

for role, pid in ROLES[:-1]:
    CASES.append((f"account-rubrics-{role}", f"""{{ account(id:"{S['root']}") {{
        rubricsConnection {{ edges {{ cursor node {{
            _id title pointsPossible criteriaCount workflowState criteria {{ _id description points }} canUpdateRubric
        }} }} }}
    }} }}""", {}, pid))

for role, pid in ROLES[:-1]:
    CASES.append((f"feedback-fields-{role}", f"""{{ submission(id:"{S['submission']}") {{
        commentsConnection {{ nodes {{ authorVisibleName canReply updatedAt attachments {{ _id displayName }} mediaObject {{ _id }} }} }}
        rubricAssessmentsConnection {{ nodes {{
            assessor {{ _id name }} rubricAssociation {{ _id hidePoints hideScoreTotal useForGrading }}
            assessmentRatings {{ _id comments points description artifactAttempt rubricAssessmentId }}
        }} }}
    }} }}""", {}, pid, "w", f"UPDATE submissions SET posted_at=NULL WHERE id={S['submission']};"))
    CASES.append((f"comments-only-{role}", f"""{{ submission(id:"{S['submission']}") {{
        rubricAssessmentsConnection {{ nodes {{
            _id score assessmentRatings {{ comments points }}
        }} }}
    }} }}""", {}, pid, "w", f"""
        UPDATE submissions SET posted_at=NULL, posted_comments_at='2026-12-11' WHERE id={S['submission']};
    """))
CASES.append(("quiz-fields", f"""{{ course(id:"{S['course']}") {{ quizzesConnection {{ nodes {{
    _id canDuplicate canManageAssignTo canUnpublish isLockedByMasterCourse
    assignedToDates {{ base dueAt unlockAt lockAt }} modules {{ _id name }}
}} }} }} }}""", {}, T, "w", dates))
