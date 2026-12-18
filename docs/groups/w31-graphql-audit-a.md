# w31 graphql-audit-a

Goal: replay the UI GraphQL documents for discussions, inbox,
notifications, modules, pages, files, announcements and the
course/user pickers (89 documents, from
w29-graphql-coverage-inventory.md) with realistic populated
variables against both servers, and make Rust match Rails.

## Result

| Gate | Before | After |
|---|---|---|
| disc_reads replay | 239/257 identical | 298/298 |
| modules replay | 330/345 | 345/345 |
| notif replay | 102/119 | 119/119 |
| inbox replay | 253/270 | 260/270 |
| disc_writes replay | 94/145 | 153/156 |
| G2 (8 spec files, both modes, slot 11) | - | 0 Rust-only failures |
| G4 (collation mutant on usersConnection) | - | caught: 14/24, 10 DIFF |

"Before" ran the first case set on the cp30 binary; later rounds
added cases (the 4 missed documents, CreateGroupCategory, a clean
graded topic), so the totals grew.

G2 specs: conversations (20), conversations_message_sending (31),
conversations_replying (11), discussion_topic_show (41: the same 4
failures in both modes), discussions_threaded (50), context_modules
(50), profile_communications (9: 1 failure in Rails mode only),
dashboard_inbox (4).

Commits:

- 8c8a1500659 Add the w31 audit-a GraphQL replay cases
- 4a925f7cb5f Check GraphQL cursors and complexity as Rails does
- 328fc8d00f7 Let the asset stream job read each user's state
- 6e821684420 Order and plan notifications as Rails does
- d371b1d10ff Match Rails for populated GraphQL variables
- db843293cb7 Extend the w31 audit-a replay cases

Replay gate: seed with `rust/scripts/graphql/w31a/seed.rb` (it loads
the w30 seed, then adds an observer, a TA, replies, read state, pages,
files, a quiz, an external tool, modules with every item type,
conversations and an account notification). Then run
`W30_DIR=<out>/ SLOT=<n> python3 rust/scripts/graphql/w30/probe.py
rust/scripts/graphql/w31a/<file>.py` for disc_reads, disc_writes,
inbox, notif and modules. Every document is sent as each role
(teacher, TA, student, second student, observer, admin, outsider,
anonymous), with missing, garbage, global and relay ids, cursors
(valid, past the end, invalid base64), filters and searches, and
page sizes above the 100 cap. Write cases ("w") restore the snapshot
before each server and diff every public table.

## What differed, and the fixes

- Invalid pagination cursors. graphql-ruby raises `Invalid input`
  for a cursor that is not strict url-safe base64. The error has the
  field's location and path, and the non-null `pageInfo` bubbles the
  connection to null. Rust ignored the cursor.
  `exec/cursors.rs` rewrites the answer the same way.
- Query complexity. `exec/complexity.rs` ports graphql-ruby's legacy
  `QueryComplexity`: connections cost `first`/`last` (uncapped, else
  20) times the children, abstract types take the max over their
  possible types, and the limit is 375000 or the graphql_tuning plugin
  setting. Over the limit is Rails' single error, before anything runs.
- `usersConnection` ordered by `LOWER(sortable_name)` under the
  database's default collation. Rails orders by the ICU `und-u-kn-true`
  collation, so "W30 Student2" and "W31 Observer" swapped places.
- `discussionsConnection` left out announcements; Rails includes them.
- Course instructors' `shortName` was null for users without one.
  Rails uses `short_name || name`.
- ReorderModuleItems rewrote, and touched, items that did not move.
  UpdateConversationParticipants saved, and bumped `updated_at`, when
  nothing changed.
- Discussion entry writes queued a second materialized-view job. The
  singleton key used the topic's global id; Rails uses the local id on
  the default shard.
- Notification policies: a pre-registered user's duplicate default
  policy no longer burns a sequence id that Rails does not burn.
- UpdateDiscussionEntry now records the module "contributed"
  requirement, as Rails' `context_module_action` does.
- The report-reply notification job had the wrong sender flag.
- CreateDiscussionTopic (graded) stored the assignment name before the
  title was set.
- Conversation participants load with Rails' exact query (no ORDER
  BY, not prepared), so Postgres picks the same plan and order.
- AddConversationMessage with a blank body now answers "Unable to
  create message without a body". CreateConversation (GraphQL only)
  accepts a blank body, as Rails does.
- The submission asset stream job gave every recipient a fixed
  "read" state. Rails computes `Submission#read_state` for each user.
- `heap_order` (DelayedNotification recipients) selected only
  `users.id`, which Postgres answers from the primary key in id order.
  Rails selects `users.*` and gets heap order.
- A GraphQL score update (graded topic writes) now queues Submission
  Graded and Grade Changed, as `grade_student` does.
- UpdateDiscussionTopic with `setAssignment: false` streamed the topic
  with its old `assignment_id`, put the fields in the wrong order, and
  renamed the destroyed assignment. Rails unlinks the assignment before
  the save, so neither title nor description syncs.
- Updating a deleted entry no longer records a module contribution.
- A topic created with a midnight `lockAt` serialized its stream item
  lock with microseconds. Rails keeps the in-memory `end_of_day`
  (`.999999999`).
- CreateGroupCategory asks for a field this schema does not have.
  Rust answered 500; it now gives Rails' static validation errors (the
  undefined field with its suggestion, each unused variable, and the
  unused fragment).

## Left

- Conversation Message, Added To Conversation and Conversation Created
  broadcasts are not ported on the GraphQL inbox path (their templates
  exist only in the `web` jobs crate). This is the
  notification_policies diff in cc-* and acm-* (10 inbox cases).
- cdt-group: Rails touches the group users' policies before the group
  broadcast, so the policy ids interleave differently.
- udt2-group: no broadcast for the group's child topics.
- ude-deleted: Rails regenerates the topic's stream item when a deleted
  entry is updated. Rust does not; for a graded topic it would also
  need `ensure_submission(only_update)`.
- Participant order on a bulk CreateConversation follows the Postgres
  plan; Rails itself flips between runs, so those cases can differ on
  either side.
- Outside this audit: `LOWER(sortable_name)` ordering, which is
  not Rails' ICU collation, is still in groups_web_rows.rs,
  outcomes_rubrics_rows.rs and quizzes_store.rs. The parsed-document
  cache in exec.rs has no size bound.
