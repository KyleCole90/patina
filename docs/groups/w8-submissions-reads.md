# Wave 8: submissions-reads (slot 6)

Start 10:30 UTC, porting done 11:35, last commit 13:50. Base 23510ea0fe4.
Rust lines: +63 -6 (plus three gate scripts). Moved 46 cp7 requests to Rust.

## Done
| Target | Moved (cp7) | Commit |
|---|---:|---|
| `submission_json submission_comments` (assignment_groups, K-5 grades) | 29 | c01297715ab |
| `speed_grader.json classic quiz` | 17 | 126165adc71 |

- assignment_groups: when `include[]=submission` comes with `submission_comments` or
  `read_state`, the groups JSON is rendered without those includes, and each
  `submission` is replaced with `render_submissions_batch` output (the full
  `submission_json` that submissions_api already uses, including read_state's
  mark_read). Only submissions the route already picked (self plus observees) for
  assignments already in the output are rendered, so visibility is unchanged.
  Shared-file changes: `render_submissions_batch` made `pub(crate)` and re-exported
  from `routes/submissions.rs` (one line). The splice lives in `routes/assignments.rs`
  (slot 7's file), as a separate function.
- speed_grader.json: the quiz version history was already ported. A diff against
  Rails showed no difference, so I removed the fallback.

## Gates
- Gate 1: `http_diff_groups.sh` gave 37 of 37 (students, observer with and without
  observed_users, teacher, an outsider refused with 403, a single group). Content
  participations are reset before each request because read_state writes. Observer
  submission arrays are sorted by id before the diff, because Rails' `submissions_hash`
  has no ORDER BY (this was already true of the ported route). `http_diff_sgquiz.sh` gave
  10 of 10 (teacher, section-limited TA, student).
- Gate 2: k5_course_grades_student (21) and k5_dashboard_observer (42): rust 63/63,
  external 62/63 (the observer "k5 schedule excluded items" example is flaky and
  failed only in external). speedgrader_quiz_submissions (7) and
  quizzes_take_quiz_student (3): 9/10 in both modes. The failure is the same
  example in both modes, "too many quiz submissions", so it isn't this change.
- Gate 3: 31 assignment_groups requests were `served="rust"` with 0 submission_comments
  fallbacks. The 3 that are left are `assignment_groups grading_period_id`. 19
  speed_grader.json requests were served by Rust with 0 fallbacks.

## Process note
`routes/submissions.rs` held slot 5's uncommitted edits until 13:14, and
`commit-paths.sh` would have committed them with mine. I also couldn't build the
shared tree, because another worker had a broken file in it. So I built and gated
in a private worktree (`/scratch/wt/w8-subreads`) and first tried to commit blobs
from that worktree with commit-paths' own mechanism. That lost the HEAD race 4 to
6 times, because guards queue on `/scratch/cargo/guard` for about 10 minutes each.
After slot 5 landed, I used plain `commit-paths.sh`. Wall time was about 2h 50m,
and about 1h 40m of it went to waiting on commits.

## Left (cp7 counts)
`submissions#show without ?preview` (53, HTML submission details page, 467-line view),
`provisional_grades#publish score recomputation` (14, needs the publish write path),
`submission_json quiz submission_history` (8, `quiz_submission_attempt_json` overlays
YAML version attributes), `submission turnitin_data` (8), `submission discussion_entries`
(8, group-category topics), `peer_review_submissions` (7), `anonymous_submissions#show` (4),
`assignment_groups grading_period_id` (3).

## Security
No authorization changed. The splice renders only submission ids the route had
already chosen. The outsider case returns 403 before any rendering.
