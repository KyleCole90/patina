# Wave 7: submissions-reads (slot 6)

Target: `submission_attempt_json discussion checkpoints` (110 at cp6, all with
`include=sub_assignment_submissions`: 84 show, 23 students/submissions, 3 show.json).

## Done
- Serializer (shared, backwards-compatible): `CheckpointRows` on `AssignmentRows`
  (`checkpoints: Option<..>`; `None` keeps every old Unported). Ports
  `checkpoints_needs_grading?` (pending_review rewrite), `sub_assignment_submissions`
  (`SubAssignmentSubmissionSerializer` + `sub_assignment_submission_json` slice),
  reply_to_entry `seconds_late` (Nth reply completion time) and `discussion_entries`.
  Landed in `f52957960af`, which carries another worker's message ("courses: resolve
  final_grades_override flag") because of a race on the shared index. Not rewritten.

## Not committed (in /scratch/wave7-leftovers/submissions-reads/)
For more than 40 minutes the commit queue (index.lock, HEAD races) kept me from
committing, and the timebox ran out. Apply in this order:
1. `submissions_checkpoints.rs` -> `rust/crates/db/src/`, `checkpoints.rs` -> `routes/submissions/`,
   scripts -> `rust/scripts/submissions-reads/`. Commit.
2. `register-line.sh` `pub mod submissions_checkpoints;` (db lib.rs) and `mod checkpoints;` (submissions.rs).
3. The `reads.rs` hunk in `wiring.patch` (`show_action` preload/finish). Commit.

## Gates (on a build of 107046b85ad + all of the above)
- Gate 1: `http_diff.sh`, 44 of 44 identical: teacher, the student themselves, another student (refused), group-free topics.
- Gate 2: speedgrader_discussion_submissions_spec (37) and graded_discussion_nav_buttons_spec (6):
  external 43/43 and rust 43/43 pass.
- Gate 3: 151 show requests `served="rust"`, 0 checkpoint fallbacks. The only
  fallbacks were `submissions_api#update` writes (slot 5).

## Notes
- `assignment.sub_assignments` has no ORDER BY. The port uses `ORDER BY ctid`, which
  matches every non-parallel Postgres plan. If that isn't deterministic enough, keep the fallback.
- Group-category topics (entries from child topics) still fall back.
- Authorization is unchanged. The preload runs before the read check but only reads,
  and its output is used only after the checks pass.
- Left: `students/submissions` path (23) needs the same preload; `submissions#show
  without ?preview` (53); turnitin_data (8); quiz submission_history (8).
