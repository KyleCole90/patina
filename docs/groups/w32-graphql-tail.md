# w32 graphql-tail

Goal: close what was left in GraphQL after w31. That means the cp29
UI-document sweep at head, bad cursors, valid ad hoc documents that got a
500, graphql-ruby's FieldsWillMerge, the favoriteCourses cache and avatars
gate, the three `LOWER(sortable_name)` sorts, and the unbounded
parsed-document cache.

## What changed

- **Collation.** `course_unassigned_members` (groups_web_rows),
  `course_students_ordered_with_inactive` (quizzes_store) and
  `find_outcome_results_for_course` (outcomes_rubrics_rows) now order by
  `sortable_name COLLATE public."<locale collation>"`. That is Rails'
  `best_unicode_collation_key` for the request locale, so "Zed 9" sorts
  before "Zed 10", as in Rails. Callers pass
  `api::locale::collation(api::locale::current())`. Quiz `submission_users`
  also emits `users` before `meta`, the order of AMS
  `ArraySerializer#as_json`.
- **Ad hoc documents** (exec.rs, exec/roots.rs, graphql.rs):
  - `course`/`account`/`term`/`assignment`/`assignmentGroup` with zero or
    two of id/sisId answer graphql-ruby's "Must specify exactly one of id
    or sisId" with a null field, after static validation.
  - A connection paged with its own `first: N` (literal, or a variable used
    only as `first`) projects the known document's field without `first`
    and cuts every nodes/edges list to N. N is clamped to 0..=100, and
    `last`/`before` are not projected. It misses (no guess) when the known
    page is full and smaller than N.
  - Anonymous ad hoc requests with `graphql_persisted_queries` on now get
    meta fields (`__typename`, `__schema`, `__type`), static validation and
    complexity/depth errors, none of which read the user.
  - When the tuning isn't overridden, the complexity check returns the
    full validate/analyze error set, so depth and complexity errors come
    back together, as in Rails.
- **FieldsWillMerge** (validate/fields_will_merge.rs): a port of
  graphql-ruby 2.5's rule. It covers field and argument conflicts and
  skips return-type conflicts (Canvas leaves `allow_legacy_invalid_*`
  unset). It keeps graphql-ruby's collect order with deferred fragment
  spreads, its visited-fragment rules, its >4-field grouping and its
  `mutually_exclusive` quirk, and reproduces the message, path and
  extensions byte for byte. The unit test `matches_rails` checks 13
  Rails-captured cases. All 228 inventory UI documents still validate
  (`GQL_DOCS`).
- **Avatars.** Three resolvers (`ops_people`, `ops_w12_inbox`,
  `ops_w31_gradebook/people`) parsed `allowed_services` with
  `== "avatars"` and so read Canvas' usual `+avatars` as off. They now use
  `submissions_ext::avatars_service_enabled` (`service_enabled?`).
- **Parsed-document cache**: bounded at 2048 entries (cleared when full).
- **Read state** (found by the gates): marking a submission read
  (`updateSubmissionsReadState`, REST `PUT .../read`) re-synced the
  student's stream item from the overall read state, so it stayed unread.
  Rails' `change_read_state` sets the stream item and then calls
  `ContentParticipation.create_or_update` without a resync. Both paths now
  use `participate_submission_counted`. The rubric path keeps the resync,
  as `change_item_read_state` does.

## Not changed, with reasons

- **Item 0, the sweep at head.** 17 coverage misses. The only Rust 500s
  where Rails answers are the `:apollo` forms of `GetModuleItemsQuery` and
  `GetModuleItemsStudentQuery` (the projector can't tell `... on Page`
  apart at `_id`). The UI sends only the plain forms, which match. The
  other misses are Apollo cache-only documents, or `CreateGroupCategory`,
  which Rails also rejects and Rust answers with the same validation
  errors. `GetModuleSequence` and `GetRubricOutcome` match.
- **Item 1, bad cursors**: already fixed at head by audit-a (4a925f7cb5f).
  The b_rubrics and b_grading bad-cursor cases all match.
- **Item 4, favoriteCoursesConnection count.** Rails writes the count to
  `Rails.cache`, which is `:null_store` in every environment Rust
  replaces, and no Rust page reads that key (the dashboard and k5 code
  never did). A write nobody reads has no observable effect, so no cache
  store was added. The avatars-on path is gated (avatars_b, avatars_d).

## Gates

All replays use `rust/scripts/graphql/w30/probe.py` on slot 6 (Rails vs
Rust from one restored snapshot: status, body, DB rows). v1 is my first
build (collation, FieldsWillMerge, avatars and cache bound already in).
The final column is v2, plus v3 for collation and avatars_b.
v3 differs from v2 only in quiz `submission_users` key order, which no
GraphQL case reaches. gradebook's one v2 diff (`gq-deleted-sub` row
order) matched on two reruns. For b_meta, audit-b's w31 result (57/62) is the
head baseline.

| Case file | v1 | final |
|---|---|---|
| w30 replay (6 files) | 335/335 | 335/335 |
| w30/teacher | 126/127 | 127/127 |
| w31/gradebook | 82/82 | 82/82 |
| w31/dashboard | 72/72 | 72/72 |
| w31/b_meta | 58/62 | 61/62 |
| w31/b_rubrics, b_outcomes, b_admin, b_peer, b_student, b_widget | 821/821 | 821/821 |
| w31/b_grading | 353/357 | 354/357 |
| w31a/disc_reads, modules, notif | 762/762 | 762/762 |
| w31a/disc_writes | 152/156 | 153/156 |
| w31a/inbox | 259/270 | 260/270 |
| w32/sweep (UI docs, all forms and roles) | 55/59 | 55/59 |
| w32/adhoc (new) | 22/47 | 42/47 |
| w32/avatars_b (new) | 5/5 | 5/5 |
| w32/avatars_d (new) | 2/4 | 2/4 |
| w32/collation, REST (new, `w32/rest.py`) | — | 6/9 |

G4: I rebuilt with only the `ops_w31_gradebook/people.rs` avatars fix
reverted. avatars_b went from 5/5 to 4/5 (`us-avatars-plus` DIFF). With
the fix restored it is 5/5.

A few runs reported fewer requests "served by Rust" (inbox 268/270,
modules 341/345). On rerun every one was served by Rust: the log reader
in `served.py` missed them, and no request reached Rails.

## Left

- adhoc (5):
  - `page-assignments-var` (`first: $n` where the known document has no
    matching variable shape) and `page-assignments-edges` (edges form)
    still get 500.
  - `page-users-big` and `page-users-2`: no registered `usersConnection`
    projection fits.
  - `anon-flag-on-course`: anonymous field resolution. Rails answers
    `course: null`. Rust has no anonymous root executor, and adding one
    means auditing each root's anonymous visibility (public courses).
- b_meta `complexity-big-first` needs `User.enrollments` without
  `courseId`, which no resolver has.
- sweep: the two `:apollo` module-item forms above, plus Apollo-local
  documents. Rails rejects those too.
- b_grading (3): post-grades row order from the Postgres plan, as in
  w31.
- inbox (10), disc_writes (3), avatars_d (2): the conversation and
  broadcast `notification_policies` rows, owned by the notifications
  area. Bodies match.
- collation (3): the collation order matches. What differs is older quiz
  `submission_users` output: Rails orders the `meta.pagination` keys
  `per_page, last, current, ...` and repeats `submitted=false` in its
  links, and with `include[]=quiz_submissions` each user's `links` comes
  right after `id`. That is the quizzes area's.

## Scripts

`rust/scripts/graphql/w32/`: `sweep.py`, `adhoc.py`, `avatars_b.py`,
`avatars_d.py` (probe.py case files), `rest.py` (REST GET diff), and
`collation.py` plus `seed_collation.rb` (sortable names "Zed 10", "Zed 9",
"zed-a", "Zed, B", "Émile, Z", a quiz, outcome results).
