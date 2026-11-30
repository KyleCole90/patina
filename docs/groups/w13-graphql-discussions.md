# Wave 13: graphql-discussions (slot 6)

Area: `routes/graphql/*`, `routes/discussions*`, `routes/pages*` (and `serializers/src/discussion.rs`). Parity scripts are in `rust/scripts/graphql-discussions/`.

## Commits (cp12 requests moved)
- `85a15a0e3be` group wiki pages that don't exist (2): `#edit` renders the new-page form and `#show` redirects. The course and group builders share `missing_page_redirect`. A built page's url is now `url_for(title)`, so `test_page` becomes `test-page` as in Rails (this fixes the course edit too).
- `9591c4015ac`, `3fe47b3d009` (mod line), `ae610c624dc` `subscribeToDiscussionTopic` (2): the payload reuses `GetDiscussionQuery`'s node builder (refactored into `discussion_node`), and the write is `change_subscribed_state`'s participant upsert. The unported-operation fallback now logs the op name and doc hash.
- `e1b65408da7` graded group topic show (3), and `417627fa111` its `embed=true` (SpeedGrader) case (1).
- `755742b70c1` `discussion_topic lock_info with assignment overrides` (4): the lock dates now come from the policy's override dates, which handle observers.
- `36add653f06` `graphql: db error` (3): `points_deducted` is NUMERIC and was decoded as an f64. These requests now reach the reads code's named fallbacks (`several assigned assessments` is a no-ORDER-BY blocker), so 0 requests moved.
- `b1b2acc84ee` logged-out wiki page show (2, `page without a login`): a public course's page renders with the anonymous shell and nil-user rights (new `Option<UserId>` variants of the rights and lock helpers). An unreadable course or page redirects to login. Gate 1 `anon/http_diff.sh` 26/26 (both page cases served by Rust); gate 2 wiki_pages 32, wiki_and_tiny teacher 6 and student 3, both modes.
- `64c0271391d` CreateDiscussionEntry graded topic (3): a first graded entry with an attachment, and entries in a group's graded child topic. This adds `ensure_submission`'s `attachment_ids` sync with attachment associations, which the existing-submission path lacked. It also fixes a fallback that came after the entry was written (the course lookup used the group id).

## Gates
- Gate 1: group_pages 20/20; subscribe_topic 11/11 with equal DB rows; group_graded 36/36 (graded fields checked present); lockinfo 10/10 (locks checked present); entry_graded 10/10 with equal DB rows (submissions, attachment associations, versions); graphql-reads `reviewer` 4/4 still passes.
- Gate 2 (check-suite ids, both modes, all passing in both): groups_pages student 60 and teacher 43, wiki_and_tiny_teacher 6, discussions_show_page_specific_user 5, discussion_topic_show 35, split_screen 7, reply_attachment 9, threaded 50, speedgrader_discussion_submissions 37, context_modules_progressions 21, da_index_student_observer 5, assignments_student 35, discussion_topics_api 245, assignment_groups_api 53, index_peer_review 9.
- Gate 3: the target fallbacks are gone from the gate 2 logs. Subscribe example: 11 of 11 GraphQL POSTs served by Rust. CreateDiscussionEntry: 42 served by Rust, 2 proxied (checkpoints, module tag).
- Gate 4: inverting subscribe's write fails `discussions_show_page_specific_user_spec.rb:116` (1 of 5). Reverted.
- Not in the check suite: the two file-tray examples behind the 2 group-page requests fail in both modes. They now stop at page-shell's `rcs services jwt group context` fallback.

## Left
- Blockers (no ORDER BY or not portable): `GetAccountNotificationPreferences` (9) and `UpdateAccountNotificationPreferences` (1, uses its serializer); `GetProgressOverview` multi-course (7); `GetMentionableUsers` (1); `getCoursePeopleQuery` ties (4); `UpdateDiscussionTopic notifyUsers` (4, needs a BroadcastPolicy port; the specs create Notification rows); `IntrospectionQuery` (1, whole-schema dump); LLM summary and insight (4); `entry participant report` (notification).
- Other areas: CreateConversation bulk, context and concludable variants (4) need an `automated` override in inbox REST (slot 7). `rcs services jwt group context` and `layout param` (`embed=false`) belong to page-shell.
- Portable, not done: CreateDiscussionEntry checkpoints (3) and module tag (1); UpdateDiscussionTopic announcement (2), attachment, overrides, fileId owner and unpublished (1 each); account-group topic show (2); logged-out discussion show (1: about 15 user-dependent steps, including read-state writes, Rails creating the course's unfiled folder, and nil-specific env values); REST `discussion_topic#update` group, assignment and section variants (6); GetStudentAssignment `assignment kind` and `unreadable submission`; duplicate, reply max depth, AcceptEnrollmentInvitation and CreateInboxSubmissionComment (1 each).

## Incidents
- Early on, `pkill -f 'target x86_64-unknown-linux-musl -p canvas-server'` matched release builds in general. It killed my build and may have killed other slots' builds running at about 17:20Z. Afterwards, the files-media, users-accounts and grading builds were still running.
- My first graded-group parity setup built topics with no assignment. The setup was fixed and the parity rerun before the entry commit, and `e1b65408da7` held.

| Cost | |
|---|---|
| Wall time | 2026-11-29 17:00 to 23:40 UTC |
| Ruby lines covered | graphql 30,855, discussions 9,980, pages 2,473 (route-groups.md) |
| Rust lines (crates) | +879 / -102 over the commits above |
| Shared-layer changes | none outside my area; within it: `missing_page_redirect` (pages), `discussion_node` (graphql), new db fns in `discussions_store`, `graphql_wave7` |
| Builds | about 16 release builds, 10 to 20 min each |

## Pass 2 (2026-11-30)
- `f9d325ece9e` REST `discussion_topic#update` tail (4 of the 6 cp12 requests). `set_assignment: false` removes the assignment through the GraphQL removal plan (`plan_graded_remove` and `finish_graded_remove` now take a `Call`; REST skips `UpdateAssignment`'s extra version). Assignment `unlock_at`/`lock_at` null the topic's dates (`prefer_assignment_availability_dates`) when an ungraded topic gains an assignment. A group child topic update that isn't only pinning returns 403. A new section-specific group topic returns Rails' 400 (`discussion_topic_section_visibilities` invalid, then `is_section_specific`).
  - Gate 1, `http_diff_rest_update.sh`: every Rust-served case identical, with equal DB rows (topic, assignment, old assignment and versions). 12 of 14 identical; the other 2 were sent to Rails on both sides and differ only in real-time stamps and setup ids.
  - Gate 2: discussion_topics_api 245 and discussions_edit_page 70, both modes. Gate 3: 2 fallbacks left in that run (below).
- Still falling back from this set: the second request of "nulls availability dates" (a graded topic; Rails stamps the assignment's `updated_at` from the real clock, which Rust can't match), and pin-only updates of child topics (`root_topic.save` resyncs the children).
- `661e09b8c04` UpdateDiscussionTopic on topics that already have a file. The file is kept (payload and stream item carry it), replaced by `fileId`, or dropped by `removeAttachment`, which wins over `fileId` as in Rails. `fileId` only needs the uploader to be the current user, so course files attach too. This moved `fileId owner` (1). The "saves all changes" request now stops at `topic state: initial post`. Gate 1 `uedit_att.sh` 11/11 with every DB table equal; gate 2 discussions_edit_page 70 and discussion_topic_show 35, both modes.
- `3d03550b77c` topic show in an account's group (2): no course (`course_id: null`), forum attachments off, account flags and checkpoints, no conditional release env, no summaries. Gate 1 `http_diff_account_group.sh` 9/9 (8 served by Rust); gate 2 discussion_topic_show 35, reply_attachment 9, groups_pages_student 60, both modes; the fallback is gone.
- `2d5af125251` a reply past `MAX_DEPTH` (1): Rails' 400 `{"errors":{"base":[...]}}`. Gate 1 `http_diff_entry_depth.sh` identical; gate 2 discussion_topics_api 245, both modes.
- Blocked on purpose:
  - CreateDiscussionEntry checkpoints (3): the payload's `mySubAssignmentSubmissions` is `sub_assignment_submissions.active.where(user_id:)` with no ORDER BY. A finished port is in `/scratch/wave13-leftovers/graphql-discussions/checkpoint_entries.patch`. With ORDER BY id it had identical DB rows (parent, both checkpoints, versions). Its payloads differed only because the list wasn't built yet. The ported GetDiscussionQuery orders the same relation by id; the coordinator can decide whether that precedent covers this.
  - UpdateDiscussionTopic overrides (1): removing an assignment that has overrides, which the removal plan refuses.
  - UpdateDiscussionTopic unpublished (1): a checkpointed topic.
- Not done: CreateDiscussionEntry module tag (1). Module progress runs inline after the entry insert, and the progression evaluator can still fall back after that write. Also the GetStudentAssignment kinds, the graded topic duplicate (`DiscussionTopic#duplicate` with an assignment), AcceptEnrollmentInvitation's score recompute, and CreateInboxSubmissionComment (its payload is the inbox serializer, slot 7).
- Incident: my account-group setup wiped the slot DB while the Rails server cached the default developer key, so later API requests got 500s until I restarted slot 6's Rails server. No other slot was involved.

- Earlier pass 2 note, not reached at that point: CreateDiscussionEntry checkpoints (3) and module tag (1). The tag needs `context_module_action` to run after the entry insert, and it can fall back after that write. Also UpdateDiscussionTopic announcement (2: the specs create Notification rows, so broadcast-blocked), attachment, overrides, fileId owner and unpublished (1 each); account-group show (2); the GetStudentAssignment kinds; duplicate; reply max depth; AcceptEnrollmentInvitation; CreateInboxSubmissionComment. `layout param` (`embed=false`) is raised in `page/shell.rs`, not in my handlers.

## Pass 2, final
- `0aea2c2f8dd` CreateDiscussionEntry on checkpointed topics (3). A student's first top-level entry submits the reply_to_topic checkpoint, and enough replies submit reply_to_entry, each at its first entry's time; the parent aggregates. Every check runs before the entry is written.
  - Accepted difference (coordinator's decision): Rails builds `mySubAssignmentSubmissions` with no ORDER BY. Postgres seq-scans `submissions`, so Rails returns heap order, which moves as rows are updated; in the parity run Rails listed reply_to_entry first. Rust orders by id, as GetDiscussionQuery does. `entry_graded_diff.py` normalizes just that list (sorted by tag, submission ids masked).
  - Gate 1: `entry_graded.sh` 13/13 identical, with DB rows equal (parent, both checkpoints, versions, jobs), all 13 served by Rust.
  - Gate 2: split_screen 7, topic_show 35, threaded 50, reply_attachment 9 and speedgrader_discussion_submissions 37, both modes. CreateDiscussionEntry: 35 of 35 served by Rust in that run.
- CreateDiscussionEntry module tag (1): left. The progression helper (`context_module_action`) writes progression rows before some of its own fallbacks, so it can't be run as a check before the entry write.
