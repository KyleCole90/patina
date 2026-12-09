# Wave 20: graphql-b

Area: `rust/crates/web/src/routes/graphql` ops files N-Z (split with
graphql-a in /scratch/wave20/graphql-split.md), plus the brief-named
GetDiscussionQuery perPage 0 (ops_discussions) and conversation
participant ids (ops_inbox_outcomes). Slot 5, worktree base b6cc6d6f42a.

## Counts
- `Fallback(` in the area files: 428 -> 407 with every change (419
  without the pending StudentContextCard/user-node commit) (ops_reads 118->114,
  ops_wave6 48->40, ops_w12_inbox 27->22, ops_wave7 64->62,
  ops_wave10 69->68, ops_w16_mentions 5->4); outside the split,
  ops_discussions 39->38, ops_inbox_outcomes 33->32.
- Proxied in the cp19 check-suite runs: none in this area before
  (the one /api/graphql hit was graphql-a's) and none after.

## What changed
- af3526d37df policy: node user visibility helpers
- 4bfded187ef graphql: projections can ask what was selected
- b8e15ba5e7c inbox: message writes match Rails' rows
- 19fc71bce32 graphql: inbox mutations read prepared ids
- 0305e88e7c7 graphql: GetDiscussionQuery with perPage 0
- 633f1a1b021 graphql: deleted topics, zone dueAt, mention ids
- a63ae58a3b8 scripts: graphql-b gate 1 probes
- pending at 23:40 (requested as one commit after its two halves
  failed the guard apart): "graphql: StudentContextCard, user nodes,
  observers" (ops_reads.rs, db graphql_wave6.rs, ops_wave6.rs). If it
  did not land, it is uncommitted in /scratch/wt/w20-graphql-b.

- policy: `node_user_visible` (GraphQLNodeLoader's User branch: read,
  self, or a shared course with read_roster where enrollments_visible_to
  holds the target), `enrollments_visible_to_contains`,
  `enrollment_visibility_sections`, `node_user_shared_course_ids`.
- executor (shared, announced to graphql-a): `GqlRequest.incoming_query`
  and `helpers::selects_field`, so a projection can tell whether a field
  was selected.
- inbox (shared REST write path, no wave 20 owner), all found by
  GraphQL gate 1 row diffs: soft deletes leave updated_at (update_all);
  add_message stores attachment_ids '' (relativize_attachment_ids); a
  changed root_account_ids spreads to participants/messages/message
  participants (update_root_account_ids); participant tags are saved
  only when they change (update_attribute); participants are walked in
  the unordered query's order.
- StudentContextCard: each field prepares its own id (wrong type, invalid
  input, padded ids give Rails' nulls/errors/500s), node user visibility,
  Enrollment/Score read, students_visible_to for submissions,
  differentiation tags as UserCourseEnrollmentLoader and the account
  setting. GetStudentAssignment: missing/invalid submissionID.
- Inbox mutations: prepared id texts for Update/Delete/Add/Create and
  ReplyConversation participants; DeleteConversations checks
  restrict_student_access and keys errors by input text; UCP wrong-type
  ids give Rails' rescued validation error.
- GetDiscussionQuery perPage 0: FloatDomainError 500 when
  entriesTotalPages is selected, 0 otherwise.
- User nodes for another user (recent grades, groups, enrollments,
  conversations), ObserversForStudents (missing/empty list, section
  limits, invalid input), comment bank too_short/too_long.
- Deleted topics answer topic/entry participant mutations as Rails does;
  the graded topic payload prints dueAt in Time.zone (CreateDiscussionTopic
  drops its zone guard; UpdateDiscussionTopic was wrong outside UTC);
  mentions read their topic id like GetDiscussionQuery.

## Gates
- Gate 1 (slot 5, rust/scripts/graphql/w20b/probe.py, HTTP + public row
  diff per write on a restored seed, logged-out/unauthorized cases):
  StudentContextCard 44/44; deleted-topic participants 16/16; inbox/user
  nodes/observers/comment bank/GetStudentAssignment/perPage 0 105/110;
  zone cases 12/12 bodies. The leftovers are Rails' bulk inserts stamping
  the DB clock (test time is frozen for Rust), random submission
  anonymous_ids, and ErrorReport request ids when Rails served both sides.
- Gate 2: 20 check-suite files on the touched ops, external 0 failures;
  rust 0 failures except dashboard_observer_spec, a different nav example
  per run (21/21 on rerun; the file has known flaky examples).
- Gate 4: comment bank MAX 65534 mutant -> 3/6 identical.
- write-safety check.py: 0.

## Left, and why
- CreateConversation conversationId of another type: Rails passes the
  ExecutionError into known_users, which calls `.to_i` on it (a 500) only
  when a recipient is unknown.
- DeleteConversations ids of another type: the 500's ErrorReport team is
  `vice` (from the mutation file in the backtrace); Rust reports name a
  team only from the controller.
- Notification preferences for another user: needs User
  read_profile/read_email_addresses over the target's courses/accounts.
- "topic not found" guards (UpdateDiscussionEntry, Delete/Restore,
  entry participant): unreachable (model validates the topic, FK exists).
- 'entry participant deleted topic' in update_entries_read_state is
  graphql-a's function; Rails serves deleted topics there too.
- The rest of the ops files' fallbacks are feature tails (outcomes,
  submission comments, ViewableSubmissions, SearchOutcomeAlignments,
  CreateDiscussionEntry/Topic side effects) left for a later wave.
