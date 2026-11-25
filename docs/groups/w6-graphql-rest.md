# w6 graphql-rest (slot 4)

The Gemini run hit a quota error about 3.5h into its box. Opus took over at
08:56 UTC, stopped porting at 10:56, and finished at 11:35 UTC.

## Recovery
- Build-checked the leftovers in a private worktree, because the shared tree
  had other workers' compile errors. The leftovers compiled.
- Read the auth path of every mutation (manage, manage_grades, comment,
  own-row checks). Each one runs before its write.
- Dropped `SetOverrideScore`. It skipped Rails' OverrideGradeChange audit,
  and grade_override_spec failed 4 of 12. Back to proxy.
- Dropped `StudentContextCard`. people_spec tray failed 3 of 75. Back to proxy.
- The original file is in /scratch/wave6-cancelled/graphql-rest/.

## Commits
ae9c91b1096 (modules gate 1 script), e7fd5fd6857 (graphql_wave6 db),
17c039008e1 (register line), 66162fc58b5 (ops plus narrowed fallbacks in
ops_grading, dashboard, batch2/3, extra, inbox_outcomes, modules).
No other shared code changed.

## Gates
1. graphql-modules parity (wave 5 debt): GetModuleItemsQuery and
   GetCourseModulesForPeerReviews 12/12 identical, including outsider and
   unauthenticated refusals. The wave 6 ops have NO http_diff yet. This is
   open, so they don't count as done under the rule.
2. Rust mode, 0 failures: dashboard_recent_grades 11, grade_override 12,
   grading_statuses_settings 12, speedgrader_comment_library 4,
   student_comment 9, dashboard_observer 22, dashboard_enrollment_state 12,
   gradebook_scheduled_feedback_release 15, people 75, srgb_grading 30,
   da_assignments 21, course_modules2_student 43,
   conversations_message_sending 31.
3. Served by Rust during gate 2. Each op was 100% proxied at cp5:
   GetRecentGrades 27, comment bank items 8, UpsertCustomGradingStatus 9,
   GetUserGroups 9, ExternalTools 9, GetUserConversations 3,
   CreateStudentSubmissionComment 2, RejectEnrollmentInvitation 2,
   UpdateLearnerDashboardTabSelection 1. Fallback left: commentBankItemsCount
   other user (1).
4. Forced GetRecentGrades to return empty: dashboard_recent_grades failed
   10 of 11. Reverted.

Gates ran on a worktree build at 666314264b1 plus my files, not on current
HEAD. The commit guard built HEAD plus each commit.

## Remaining
GetAssignments, getCoursePeopleQuery, GetStudentAssignment, SetOverrideScore
(audit), StudentContextCard, SetAssignmentPostPolicy (doc hash missed, 10
proxied), AcceptEnrollmentInvitation (1 proxied), and the other
graphql-proxied ops.
