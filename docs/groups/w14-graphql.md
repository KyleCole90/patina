# Wave 14: graphql (slot 5)

Area: `routes/graphql/*`. Parity scripts are in `rust/scripts/graphql/w14/`.

## Commits (cp13 requests moved: 6)
- `fd48a3a417b` (shared, inbox) + `9b12cb3d83a` CreateConversation `bulkMessage` (2). REST create gets `create_with(graphql)`: the mutation doesn't mark bulk messages `automated`, and its batch goes async past `max_group_conversation_size` (Rails answers `conversations: []`).
- `175be9aae97` (shared, inbox) + `57fedab3a40` CreateConversation concludable course (1) and context recipients (1). Course contexts now run the mutation's `validate_context` on the normalized recipients: `send_messages` or (no recipient needing it and a membership), `soft_concluded_course_for_user?` (term overrides, section dates; it falls back only where the answer depends on visible sections), and the enrollment count. REST normalize expands a differentiation tag when the course grants a `manage_tags_*` right and it isn't a non-bulk group conversation; the two error cases stay with Rails.
- `0774b7be82c` CreateInboxSubmissionComment (1). This reuses the ported `createSubmissionComment` write. The payload is the inbox comment node, built once before the write, so every fallback comes before any write. Its document hash matches the logged `4435af…`.
- `6bbffb22629` entry participant report (1): upserts `report_type` and enqueues `DiscussionEntry#broadcast_report_notification(report_type)` when the row changed. Repeating the same type stays with Rails, which answers it with a 500.

## Gates
- Gate 1: `bulk.sh` 9/9, `ctx.sh` 11/11, `isc.sh` 7/7, and DB rows equal in all three (conversations, participants, messages, batches, jobs; comments, viewed rows, participations). `report.sh` 6/6, except the repeat-type case: both servers send it to Rails, which returns a 500, so the responses differ only in `error_report_id`. Participant rows and report jobs are equal. Allowed difference: Rails loads `conversationParticipantsConnection` with no ORDER BY, so `bulk_diff.py` sorts only that list.
- Gate 2 (check-suite ids, both modes, all passing in both): conversations_message_sending 30, conversations 20, replying 11, search_and_select 5, conversations_api 117, conversations_submission_comments 2, assignments_v2/student_comment 9, discussions_threaded 50, discussion_topic_show 35, split_screen 7.
- Gate 3: CreateConversation 10/10 served by Rust, CreateInboxSubmissionComment 1/1, CreateStudentSubmissionComment 2/2, UpdateDiscussionEntryParticipant 3/3. None of the target fallbacks appear in the gate 2 logs.
- Gate 4: the bulk build without the async branch failed `conversations_message_sending_spec.rb:455` (1 of 30); the fix passes it.
- `table_tests` passed before each gate.

## Left
- Real blockers (no ORDER BY): GetProgressOverview multi-course (7, `Course.where(id:)`), getCoursePeopleQuery asc ties (4), GetStudentAssignmentWithReviewerSubmission (4: the reviewer's two `assigned_assessments`; porting `assignment kind`/`unreadable submission` would only move them to that blocker), gradebook moderated submissions (2), GetAccountNotificationPreferences (10) and Update (2) (`notification_policies` heap order plus default-policy writes), GetMentionableUsers (1).
- Out: IntrospectionQuery (1, whole-schema dump). CreateDiscussionTopic broadcast (1) waits on slot 6's notification writer.
- Portable, not done: GetExternalToolsQuery with tools (1: ContextToolFinder placement scope, context controls, collation order, placement settings); AcceptEnrollmentInvitation student (1: `Enrollment#accept` callbacks); CreateDiscussionEntry module tag (1, see w13); commentBankItemsCount other user (1: `legacyNode(User)` visibility; in this spec `userId` is `ENV.current_user_id`, so the cp13 request looks like a cross-example race).
- Found, not fixed: AcceptEnrollmentInvitation for non-students only updates `enrollments.workflow_state`; Rails' `recalculate_enrollment_state` also updates `enrollment_states`, which Rust's policy reads.

## Incident
- At ~13:04Z, `git stash; rebase; stash drop` on my clean worktree dropped another worker's stash (`c2d66b31a67`, assignments-show files). Stashes are shared across worktrees. I restored it with `git stash store`; its content was already in HEAD (`a4894d08207`, `3d4a8229fab`). I told the coordinator.

| Cost | |
|---|---|
| Wall time | 2026-11-30 03:15 to 15:15 UTC |
| Ruby lines covered | graphql 30,855 (route-groups.md) |
| Rust lines (crates) | +477 / -74 over the 6 commits |
| Shared-layer changes | `inbox/conversations.rs`: `create_with`, `create_recipient_ids`, tag recipients (`fd48a3a417b`, `175be9aae97`) |
| Slowed by | 15 to 30 min release builds under load; one build hit the 30 min task limit |
