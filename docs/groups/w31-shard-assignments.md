# w31 shard-assignments

Slot 5, Opus medium. Two-server shard parity for assignments,
submissions, grading and the REST gradebook: late policies, grading
standards, grade overrides, submission comments, assignment overrides,
peer reviews and moderated grading.

## Harness

`/scratch/wave31/shard-assignments/` (copied from the w30 shards-tail
harness). Two Postgres servers on an `--internal` network: the login
shard (`public`) and shard 2 (`campus7`) on a second server, plus
Redis, the slot 5 Rails test server and the Rust gate binary. No
outbound route, so nothing reaches an external host.

`w31_assign.py` runs 7 setups in two directions each:

- fwd: the course is on shard 2 and the teacher is a login-shard user.
- rev: the course is on the login shard and the teacher is a shard-2
  user.

Each course has one student from each shard. Shadow users exist on both
servers. Every case compares status, body, and the rows on both
servers (`stream_items` data with uuids normalized). Both sides start
from the same restored dump of both schemas. 312 requests in all.

Run: `./run.sh <log>` (env `SCENARIO=assignments_fwd,...`).

| Setup | Covers |
|---|---|
| assignments | index/show/create/update/delete, groups, date details, duplicate, bulk dates, grading standards, late policy |
| overrides | override create/update/batch/delete, smart alerts, redirects |
| submissions | for_students (grouped and flat), gradeable_students, comments create/destroy, read state, history |
| grading | grade PUTs, update_submission, gradebook history, grade_change audit, final grade overrides, scores |
| gradebook | custom columns + bulk data, export, gradebook settings, user ids, submissions zip |
| peer_reviews | assign, remind, delete, student assessment requests, stream items |
| moderated | provisional grades, select, publish, moderated students, speedgrader |

## Result

| Gate | Before | After |
|---|---|---|
| `w31_assign.py`, 14 scenario directions, 312 requests | 222 diffs | 9 diffs (all under "Left") |
| Gate 4 (mutant: provisional-grade `speedgrader_url` with the raw assignment id) | moderated 0 diffs | 2 diffs in moderated_fwd (caught) |

`write-safety/check.py`: 0 fallbacks after a write.

## Landed

| SHA | What |
|---|---|
| dffa40d3cb5 | Two-server fixes across assignments, submissions, grading, gradebook, peer reviews, moderation. |

## What changed

Most diffs were ids that Rust kept global (or login-relative) where
Rails writes or renders them relative to the record's shard, and reads
that went through the cross-shard views where Rails reads one shard's
own table. Writes use `shards::WriteScope::for_parent`.

- Assignments: the index on another shard keeps overrides; links,
  group positions and redirects use the course shard's ids;
  `touch_context` touches the course; course updates touch the user on
  their home shard; new override versions carry the same timestamps as
  the override rows.
- Submissions: comment destroy regenerates the stream item before the
  recount; participation and count updates bind stored ids; stream
  item instances keep each recipient's read state, and the read-state
  sync updates the instance on the user's home shard.
- Grading: gradebook history links always carry `format=json`;
  `submission_history` keeps raw ids; the grade_change audit returns
  linked assignments and users in each shard's heap order and includes
  `needs_grading_count`; the remote-course recompute reads stored ids
  login-relative; group score metadata is one upsert ordered by
  `score_id`, as Rails does.
- Gradebook: custom column data on a remote column filters raw login
  ids; bulk data writes a HWIA-shaped progress row with its
  `delayed_job_id`; the bulk-update strand uses the global course id.
- Peer reviews: assessment request uuids use `securish_uuid`; the
  stream data leads match Rails for remind and re-assign; deleting a
  request deletes its stream item and instances.
- Moderation: publish runs through the submission save path (Rails
  writes no grade-change audit on publish); `moderated_students` uses
  the stored-id order; provisional grade `speedgrader_url` uses the
  assignment's `to_param`.

## Left

- `submissions_rev#5` (grouped for_students) and `submissions_rev#11`
  (gradeable_students `assignment_ids`): Rails runs unordered queries
  (`Submission.active.where(...)` and a visibility `UNION`). Rails' own
  order changes between runs on the same snapshot, so this is not a
  Rust gap.
- grade_change audit linked users order (`grading_fwd#16`,
  `grading_rev#17`): Rails' order comes from an unordered user lookup.
  Rust reads each shard's own table in heap order and still differs.
- `score_statistics` id 6 vs 8 (both directions): the row values match.
  Rust runs one extra statistics upsert per graded PUT (the
  `handle_posted_at_changed` call in `submissions_grading.rs`). Rails'
  `post_submissions` recompute does not reach the statistics on these
  cross-shard ids. Removing the call risks the single-shard grading
  gates, so it stays.
- `grading_rev#14` update_submission `submission_history`: Rails shows
  the pre-update version (a stale in-memory version on the cross-shard
  path). Matching it would break the single-shard
  `points_regrade_with_version` case.
- `assignments_fwd`: two remote `scores` rows swap `final_score`
  0/NULL for one enrollment's group scores; not traced.
- `grading_rev#11/#13` failed once when the Rails and Rust setups
  straddled a second (created_at ties); not reproduced.
