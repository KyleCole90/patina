# w32 shard-tail

Slot 7, Opus medium. Leftover two-server shard diffs from w31:
the remote quiz publish, shard-assignments, shard-files-comms
`stream_items_post`, and a shard-users-accounts rerun with a new
observer-link scenario.

## Harness

`/scratch/wave32/shard-tail/{qd,asg,fc,ua}`: copies of the four w31
harnesses with containers named `w32-shard-tail-*` on the `--internal`
network `w32-shard-tail-net` (login shard `public`, shard 2 `campus7` on
a second Postgres server, Redis, the Rails test server, the Rust gate
binary). Nothing reaches an external host. Every gate is Rails vs Rust
from the same restored dump of both schemas.

Harness changes:
- The `lti_id` uuid normalizer accepts a single-quoted uuid (Psych
  quotes uuids that look like octal).
- ua gained `observees_shared_root`: PUT/GET/DELETE/PUT of a remote
  student's observer link where the observer and the root account are
  on the login shard.

## Result

Final binary b11 (worktree head `a3568e0d433` plus this work).

| Gate | Before | After |
|---|---|---|
| qd quizzes_deep | 7 | 0 |
| qd question_banks, quiz_lti | 0 | 0 |
| qd discussions_deep | 3 | 0-2 (unstable, see Left) |
| asg (14 directions) | 9 (w31), 7 at head | 6, all Rails-unstable |
| fc stream_items_post | 21 (w31), 5 at head | 1 (not shard) |
| fc files, notifications, stream_items | 0 | 0 |
| fc conversations, conversations_local | 1, 3 | 1, 3 (Left) |
| ua 7 w31 scenarios | 0 | 0 |
| ua observees_shared_root (new) | 1 | 0 |
| w29 six domains | 0 | 0 |
| p4 domains | 0 | 0 |
| p4 enrollments | 1 | 1 (harness, same at head) |

G4: a mutant that keeps observer links on the observer's shard only
(`g4_mutation.diff` in the notes) fails `observees_shared_root`
(`remote_user_observers` rails=1 rust=0). The reverted b11 passes.

## Rails behaviors mirrored

Quiz publish (`quizzes_api` update with a linked assignment):
- The assignment save's after_save effects run in Rails' order:
  `update_submissions_later` (graded submissions resave: `lti_id`, user
  touch), `update_cached_due_dates` (SubmissionLifecycleManager
  recompute, progressions outdated), and
  `update_grades_if_details_changed` (a recompute after commit).
- A publish-only version leads with `workflow_state` alone.
- The stored `quiz_data` group keeps `e.attributes` order and its
  `created_at`/`updated_at`, and group questions keep `position` only
  when the question data stored it. Psych anchors repeat for the shared
  `TimeZone` and `published_at` objects.
- The graded quiz submission's version 1 keeps column order for a new
  record and anchors `graded_at`/`posted_at` when `posted_at` came from
  `graded_at`.

Grading:
- The posting step skips its own `update_score_statistics`; the
  pre-update emulation already wrote Rails' one stale upsert.
- Gradebook history pages run Rails' `ORDER BY graded_at DESC LIMIT`
  on the course shard, so equal `graded_at` ties keep Postgres' order.
- `update_submission`'s history sorts versions by `created_at`, as
  `submission_history` does. A version written by the setup clock sorts
  after a frozen-clock one. Comment fields come from the version yaml.
- Inline in test mode, `Course#recompute_student_scores` from a
  login-shard request re-relativizes the course-relative user ids in
  `GradeCalculator#enrollments_by_user`, so a remote course's own
  students keep their old scores. The test-mode controller recompute
  skips them. Production queues the job on the course's shard and is
  unchanged.

Discussions, messages, observers:
- A first discussion entry saves its submission twice
  (`submit_homework`, then the attachment list), and each save upserts
  the singleton jobs. The repeat upserts use up job ids.
- Announcement mail renders course and topic ids relative to each
  recipient's shard (`2~1` for a login-shard user, `1` on the remote
  shard). The `deliver_batch` job goes on the login shard with
  login-relative message ids.
- `User#participating_course_ids` (`only_active_courses`) reads
  enrollments on `in_region_associated_shards`, which is
  `[Shard.default]` in OSS.
- `UserObservationLink.create_or_restore` writes the primary row on the
  student's shard and a copy on the observer's shard, and destroy
  deletes both. The link's root account ids are listed once.

## Left

- asg, Rails-unstable: `submissions_rev#5` and `#11`, grade_change
  linked users (`grading_fwd#16`, `grading_rev#17`), and
  `peer_reviews_rev#3`/`#13`. Rails' peer review index has no
  `ORDER BY`, and identical Rails-only runs returned different first
  rows.
- qd discussions_deep, unstable: `#35` `new_entries` and the remote
  `stream_items` entry list follow heap order for equal `created_at`.
  Rust's physical layout of `discussion_entries` varies between runs
  (line pointers reused after pruning). b8 passed; b11 showed 2.
- fc `/dashboard-sidebar`: leading whitespace of the empty to-do
  partial. This is not a shard issue; w31 handed it to http-diff-html.
- fc conversations (1) and conversations_local (3): Rust does not
  broadcast Conversation Created (policies, message, deliver job). This
  is the w31 Left item and needs a notification port.
- p4 enrollments `reverse`: the harness's Rails runner boots, and
  `CanvasSecurity.validate_encryption_key` writes `encryption_key_hash`
  into `settings` during the Rails phase only. Head has the same diff.
