# w5 graphql-grading (slot 4)

The Gemini worker hit a quota error about 2h20m into its box and left 9.2k lines uncommitted. Opus took over: it compiled the leftover code on HEAD, verified it in both modes, and committed it unchanged. Start 2026-11-24 21:59 UTC, end 2026-11-25 01:10 UTC (takeover only).

## Commits
- `afa798ab19e` db module for asset reports (Gemini)
- `11ccd22b9ae` 19 grading GraphQL ops (Rust +9.2k lines; parity scripts +1.6k lines)
- Shared-code commits: none.

## Requests moved (Gate 3, rust-mode runs of all 50 spec files that proxied these ops at cp4)
The 19 ops: GetCourseAssignmentsAssetReports, LtiAssetReportsForStudent, Gradebook{Outcomes,Submissions,Assignments,Student,SubmissionComments}Query, GetPeerReviewConfiguration, GetAllocationRules, GetPeerReviewAssignment, GetReviewerSubmission, GetStudentSubmissionComments, GetGradeSummary, NextSubmission, GetAssignmentScheduledPost, GetRubric, SpeedGraderLegacy_CommentBankItems, AccountGradingStatusQuery, GetAssignedStudents.
- Before (cp4): 943 proxied, 0 Rust.
- After: 853 Rust, 90 proxied. Top requests served by Rust: AssetReports 115, PeerReviewAssignment 98, GradebookOutcomes 77, GradebookSubmissions 65, GradebookAssignments 64, AllocationRules 60, PeerReviewConfiguration 58, ReviewerSubmission 56.

## Still a fallback, and why
- Grade summary with grading periods (15), checkpoints in gradebook assignments, submissions and students (33), peer review assignment overrides (10), student comments with media or attachments (9), DA visibility in asset reports (12), and gradebook students with a grading standard or grading periods (5). These need models that are not ported yet, so each one hands off to Rails under its own named reason.
- Moderated submission comments (2), rubric assessment version lookup, and non-teacher comment visibility: no spec input to verify them against.

## Gates
1. HTTP parity (`rust/scripts/graphql-grading/http_diff.sh`): 110/110 identical, including outsider and anonymous refusals. Ran on the takeover build and again on the HEAD `58d4ba8e1b7` build.
2. Check suite on 50 spec files: 9 whole files plus 164 targeted example ids from 41 more files, in external and rust modes. 0 Rust-only failures. One example fails in both modes, so it is not this group's: `student_grades_page_assignment_details_spec.rb:108` (quantitative data restricted). On the HEAD build, 5 files in rust mode (srgb_grading, srgb, peer_review_rubrics, peer_review_widget, student_grades_page) all pass.
3. See "Requests moved". The full log is `tmp/w5gg-v3/rust-server.log`.
4. Negative control: GetPeerReviewAssignment changed to return `assignment: null` makes assignments_peer_reviews_student_spec fail 53 of 54. Reverted.
- `table_tests`: pass on HEAD.
