# w30 graphql-coverage

Goal: answer the 42 UI GraphQL documents of cp29 part 1 (Rust 500,
Rails 200) and fix the graphql two-server scenario.

## Result

| Gate | Before | After |
|---|---|---|
| cp29 part 1 docs, Rust 500 / Rails 200 | 42 | 17 |
| w30 replay gate (probe.py, 6 case files) | n/a | 335/335 identical, all Rust |
| graphql two-server scenario | 9 failures | 0 (PASS, DB same) |
| G2 both-modes, 17 spec files (slot 1) | | 0 Rust-only failures |
| G4 mutant (share.rs inactive association) | | caught, 2 DIFFs |

Commits:

- af9573df191 Answer 25 more UI GraphQL documents in Rust
- 6a86a04db72 Write a GraphQL topic update on its own shard
- b498cb81bf1 Add the wave 30 GraphQL replay gate

Replay gate: `W=1500 python3 rust/scripts/graphql/w30/probe.py
rust/scripts/graphql/w30/<file>.py` (seed: `seed.rb`; cases with real
populated variables and with empty variables for every document).

G2 specs: discussion_topics_api, notification_preferences_api,
discussion_topic_show, discussions_edit_page, discussions_threaded,
speedgrader_discussion_submissions, notifications,
profile_communications, graded_discussion_nav_buttons,
account_admin_rubrics, rubrics_index, rubrics_form,
assignments_direct_share_import (one Rust 503 flake; 8/8 on rerun),
module_direct_share_import, assignment_locked, student_comment,
gradebook_scheduled_feedback_release (one external-only failure).

Two-server notes: updateDiscussionTopic's row write now runs in
`shards::begin_translated`. setAssignmentPostPolicy's
`postPolicy { _id }` fits the new full post-policy document. The
updated_at diffs followed from the two 500s. The harness copy that
was used (w30g-* containers, own --internal network) needs the
untracked `Gemfile.rails80.plugins.lock` in the worktree.

## What's left (17 documents)

| Document | Needs |
|---|---|
| SearchStudents (apollo, plain) | SubmissionSearch with states, enrollmentTypes, userSearch (UserSearch.for_user_in_context), orderBy; submissionStatus, submissionDraft, submissionHistories, user email/avatar |
| GetTeacherAssignment, GetTeacherAssignmentDeprecated | teacher assignment page reads |
| SetWorkflow, SaveAssignment | the `updateAssignment` mutation (absent in Rust) |
| CreateSubmission | the `createSubmission` mutation (sg::submit_homework, attachment copy) |
| GradebookQuery, Gradebook__GetAssignmentGroups/GetAssignments/GetEnrollments/GetUsers | Gradebook GraphQL reads |
| GetDashboardCards (2 variants), GetDashboardActivityStreamSummary (2) | card logic lives in web-users cards.rs |
| GetUserCoursesWithGradesConnection | User.enrollmentsConnection(currentOnly) with grades and grading standard |
| CreateSpeedGraderSubmissionComment | draftComment input; comment, draft, mediaCommentId, author payload |

Do not land /scratch/wave27/graphql-docs/w29-unlanded-mutations.patch
as is: its generic resolver nulls unknown fields.
