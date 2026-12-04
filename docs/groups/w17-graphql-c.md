# w17 graphql-c

Slot 10. 2026-12-04. Owns the discussion half of the GraphQL one-off resolvers
(`git grep -i -E 'Fallback\("graphql: [^"]*(entry|topic|discussion|participant|mention|entries)'`
in `routes/graphql*`). Log: `/scratch/wave17-leftovers/graphql-c/LOG.md`.

## Count
On HEAD `baa7042be12`:
- Brief regex: **268 before, 254 after**.
- All `Fallback(` in `routes/graphql*`: **991 before, 976 after**.

## What changed
- `79a38b36f69` (shared): `graphql.rs` `subject_context` and the new
  `db::graphql_w17_discussions`.
  - Rails' `get_context` sets `@context` to the topic's course for
    CreateDiscussionEntry. Because of that, every 2xx bumps the poster's
    enrollment `last_activity_at`.
  - Rust now finds that enrollment before it executes and puts a
    `PendingActivity` in the `ActivitySlot`.
  - These cases still go to Rails: a relay or non-numeric topic id, an
    inactive course or group, and any other context type.
- `58586aef60e`: the resolvers.
  - "not found" and "insufficient permission(s)" `ExecutionError`s now use
    graphql-d's `root_field_error` (`f68f29dd767`) instead of falling back:
    - Update/DeleteDiscussionEntry
    - Create/UpdateDiscussionTopic
    - UpdateDiscussionTopicParticipant
    - UpdateDiscussionEntryParticipant
    - UpdateDiscussionEntriesReadState
    - subscribeToDiscussionTopic (`unauthorized` on a subscription hold)
    - updateDiscussionReadState
    - CreateDiscussionEntry on an unreadable topic
  - The removed local `field_not_found` copy is gone.
  - Missing rows that Rails doesn't rescue:
    - RestoreDeletedDiscussionEntry and CreateDiscussionEntry give
      `Fallback::NOT_FOUND`, which is Rails' API 404.
    - GetDiscussionQuery/ForEdit on a missing topic stay proxied (Rails
      500s).
    - Subentries/AllRootEntries on a missing entry give a null `legacyNode`.
  - UpdateDiscussionTopicParticipant creates a missing non-author participant.
  - UpdateDiscussionEntriesReadState with empty ids answers
    `discussionEntries: null`.
  - CreateDiscussionEntry on graded topics:
    - Teachers are served whether or not the topic has overrides.
    - Students are served on differentiated assignments when they have an
      active submission and the assignment has no checkpoints.
    - The stream item goes only to participating admins and to students who
      can see the assignment (Rails' `active_participants_with_visibility`).
    - Topics whose assignment is in a module run the module action.
    - The participate `asset_user_accesses` row is written (Rails'
      `prep_page_view_for_create_discussion_entry`).
    - The stream item YAML uses the topic as loaded before the write, with
      Loaded times, as REST entry_create does (`345513588cd`).
- `58406e57973`: gate scripts in `rust/scripts/graphql/w17c/`
  (`run.sh nf seed_nf.rb`, `run.sh gd seed_gd.rb`).

- `c2f8325f16f`: GetDiscussionsQuery asked the Course policy for `manage_forum`,
  which no Course rule names. Rails' `discussions_connection` never checks it.
  A debug build panicked on that request (`Policy::grants`' `debug_assert`),
  and release answered false, so the check now asks only `read_as_admin`.
  graphql-d found this. Gate 1 (`run.sh dq seed_nf.rb`, release): 10/10
  identical, all 10 served by Rust.

## Gates
- Gate 1, not-found family (`nf`): 268/270 identical. Rust served 254; 16 were
  proxied on purpose (the GetDiscussionQuery/ForEdit missing-topic 500s).
  - The 2 misses come from earlier code: on UpdateDiscussionTopic, a teacher's
    title-only success writes the stream_items YAML in a different key order
    and time style than Rails. AR's lazy attribute order puts `unlock_at` and
    `lock_at` first.
- Gate 1, graded entries (`gd`, 6 topics × teacher/s1/s2/outsider/logged out):
  24/30 identical, with all 30 served by Rust and every HTTP response
  identical.
  - The 6 row diffs are all `context_module_progressions` from the shared
    module action, which this change didn't touch. They appear for students
    on t_mod, t_top (a path Rust already served) and the ungraded t_modplain:
    - `lock_version` is 4 in Rust and 3 in Rails.
    - When posting to an M2 topic, Rails also creates a fresh `locked`
      progression for M1, and Rust doesn't.
- Gate 2 (external, rust; release build; slot 10): 14 files, 357
  check-suite examples, 0 Rust failures.
  - The files are discussions_threaded, discussion_topic_show,
    discussion_permission, discussions_edit_page, discussions_new_page,
    speedgrader_discussion_submissions, discussions_overrides,
    discussion_entry_restore, discussions_split_screen, discussion_pin_post,
    discussions_reply_attachment, student_planner_graded_ungraded_discussion,
    graded_discussion_nav_buttons and discussion_group_submit.
  - The only failure was discussion_topic_show in external mode, 1 example,
    which fails with Rails alone.
- Gate 3: during gate 2, Rust served all 1618 `/api/graphql` requests, with 0
  fallbacks of any kind.
- Gate 4 (own target dir): I broke the error position on purpose
  (`column + 1`), and nf dropped to 108/270 identical, so the gate catches it.
- `table_tests` passes. write-safety `check.py` reports 0.

## What is left
- Mentions read/parse (a Nokogiri round-trip of the message HTML).
- Deleted-topic guards. Rails' behavior differs by resolver.
- Relay and odd-format id fallbacks belong to the ids-a family.
- UpdateDiscussionTopic stream YAML key order (see gate 1).
- Late graded submit: the shared `submissions_grading` version YAML writes
  `points_deducted` as `0.0` where Rails writes `!ruby/object:BigDecimal`.
- Module action progression `lock_version` and the fresh-progression
  difference (see gate 1).
- UpdateDiscussionEntriesReadState where no entry is active: Rails 500s, so it
  stays proxied.
- REST entry_create lacks the differentiated-assignment stream visibility
  filter that this change added to GraphQL.
- CreateSubmission (graphql-d) has the same `get_context` activity gap that
  `subject_context` closes for CreateDiscussionEntry.
- Students on differentiated assignments without an active submission, or
  with checkpoints, and group-context graded stream items still go to Rails.
