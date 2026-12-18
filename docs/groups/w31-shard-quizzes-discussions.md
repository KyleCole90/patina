# w31 shard-quizzes-discussions

Slot 6, Opus medium. Deep two-server shard parity for classic quizzes,
New Quizzes LTI launch data, and discussions and announcements. The
course, its quiz, and its topics live on the remote shard (`campus7`).
Requests come from a login-shard student (`s1`), a remote student, and
a login-shard sub-account admin. Harness:
`/scratch/wave31/shard-quizzes-discussions/` (copied from w30
shards-tail; scenarios in `w31_qd.py`).

## Result

| Gate | Requests | Before (base binary) | After |
|---|---|---|---|
| quizzes_deep | 41 | 40 | 6 (DB only, see Left) |
| question_banks | 11 | 14 | 0 |
| quiz_lti | 10 | 14 | 0 |
| discussions_deep | 43 | 45 | 0 |
| w29 two-server (calendar, modules_pages, outcomes_rubrics, groups_collab, analytics, graphql) | | regression check | 6/6 PASS |
| pass-4 domains (10 scenarios + jobs) | | regression check | 0 |
| pass-4 enrollments | | regression check | 0 |

Every gate compares status, body, headers, and every DB row on both
shards. Each side starts from the same restored snapshot.

G4: build 9 reverted one fix, the `sessionless_launch` URL id back to
the raw global id. quiz_lti then failed on exactly the two launch
requests (#3 and #4: `url` `courses/20000000000001/...` against Rails'
`courses/2~1/...`). Restoring the fix brought it back to 0. The base
binary also fails all four gates (the Before column).

## Landed

| SHA | What |
|---|---|
| 9e60a72b3d7 | Quiz and discussion cross-shard parity (below). |

## What Rails does on a remote shard, and Rust now mirrors

Each item is a Switchman behavior that reaches the API or the DB. All
were confirmed against the Rails side of the gate.

Discussions:
- Queries without a primary-key condition run on `Shard.current` (the
  login shard). This holds for `preload_subentry_counts`, the
  participants preload and `can_unpublish` in `discussion_topics_api_json`
  batch mode, `DiscussionEntryParticipant` read state, forced flags, and
  ratings in the view, and the pin's `add_to_list_bottom` maximum.
- `acts_as_list` `update_order` compares global ids on the remote.
  Only the position shifts land.
- `unread_for` splices the raw local user id into SQL.
- `destroy_stream_item_instances` deletes on the login shard only.
- `discussion_entries` has `order(:created_at)` and no tiebreak.
  Entries with equal timestamps keep heap order, so Rust dropped its
  `id` tiebreak.
- The view's `participants` come from `Shard.partition_by_shard`:
  shards in first-appearance order, then table order within each.
- Writes go through the parent's shard (translated transactions).
  Ratings update only when the value changes.

Quizzes:
- A quiz submission started by a login-shard user stores the raw user
  id. Extensions then create a settings-only quiz submission that
  links the submission. The student's `quiz_submissions` index returns
  `submitted_attempts`, which is empty for that row. Rust no longer
  falls back to the row itself.
- `QuizSubmission#filter_attributes_for_user` drops `score` and
  `kept_score` when the linked submission's `user_can_read_grade?` is
  false. This filter had no Rust port at all.
- SimplyVersioned yaml holds shard-local ids. Rust now localizes the
  top-level ids of quiz submission versions and the stream item yaml.
  `quiz_data` ids are stored local and globalized on read.
- The API `complete` snapshot merges the stored `submission_data`
  without changing key types (`:validation_token`, `:cnt`, and
  `:attempt` stay Symbols).
- Publishing a quiz flips its assignment's `workflow_state`, which
  queues `refresh_content_participation_counts`
  (`workflow_change_refresh_content_partication_counts`).
- The grading body prints local ids. The submissions index orders by
  the stored `user_id`. Progress URLs, launch URLs, and pagination
  `Link` headers use `to_param` (`2~1`).
- The stats report `Progress` writes on the quiz's shard.

Submission history (`include[]=submission_history`):
- `version.model` is a new record on the login shard. Its yaml
  `user_id` and `grader_id` read relative to the login shard. A stored
  `10000000000003` is user 3, and a remote student's local `2` stays
  `2`. Its discussion entries are looked up by that id.
- `submission_attempt_json` sets `attempt.assignment = assignment`, so
  `assignment_id` is global.

New Quizzes LTI:
- `opaque_identifier_for(user)` saves `users.lti_context_id` on first
  launch. Rust computed the id without saving it.

## Not gated

- The quiz and discussion HTML pages. Rust needs the webpack and rev
  manifests under `public/dist`, which no worktree has, so it answers
  "page assets did not load". LTI launch data is gated through the
  `sessionless_launch` API instead.
- Three Rails 500s on the remote shard were dropped from the scenarios.
  They are Rails cross-shard bugs that Rust need not copy: quiz
  submission events POST (a partition FK on the login shard), regrade
  question PUT (`quiz_regrades` on the login shard), and topic
  duplicate (the `root_account_id` FK).

## Harness fixes (in `/scratch/wave31/shard-quizzes-discussions` only)

- Rust reads Redis from `CANVAS_REDIS_HOST` and `REDIS_HOST`. Without
  them, the sessionless launch failed with `getaddrinfo` (`redis:6379`).
- `anonymous_id`, `validation_token`, and wall-clock times are random or
  real-clock values on both servers. They are normalized in versions,
  stream items, and quiz submission snapshots.
- `login_base.sql` carries the `encryption_key_hash` settings row, as
  w30 shards-tail found.
- The pass-4 assignments scenario once showed Rails YAML-quoting an
  `lti_context_id` uuid that starts with `0`. That is random, and it
  did not recur.

## Left

All six quizzes_deep diffs come from one Rails request, the remote
quiz publish (`PUT quiz[published]=true`):
- `users.updated_at` of both students, touched at request time (a
  remote `id = 2` and a login `id = 3` touch after the score
  recompute). Rust leaves the setup-time value.
- `scores.final_score` is 0 in Rails and NULL in Rust.
- `submissions.lti_id`: Rails saves the two lifecycle-created
  submissions through ActiveRecord (`set_lti_id`). Rust's are NULL.
- The `Quizzes::Quiz` version 3 yaml attribute order, and the
  `Submission` version 1 order of the graded quiz submission.
- The stored `quiz_data` group entry shape (Rails keeps the group's
  `created_at`, `updated_at`, and `root_account_id`) and its
  `published_at` anchors.

The next owner should trace the publish's assignment save on the
remote shard with `log_statement=mod` on both containers. That is how
the touches above were found.
