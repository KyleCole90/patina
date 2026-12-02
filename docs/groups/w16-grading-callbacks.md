# Wave 16: grading-callbacks (slot 6)

2026-12-02 18:40 to 22:10 UTC. Rust's shared grade path (`submissions_grading`)
wrote less than Rails' `Submission` save, so grade writes fell back before
writing. Ported the callbacks once; every grade and submit caller gets them.

## Commits
- `aa4c1d82769` shared: `ServiceCall.request_id` (the request context id), for
  auditor `request_id` on LTI service writes.
- `a7231843e43` shared callbacks (`db/score_statistics.rs`,
  `db/submission_callbacks.rs`, `submissions_grading.rs`, `grade_calculator.rs`,
  `submissions_rows.rs`): stream item and instance (`on_update_send_to_streams`,
  after_update, `read_state`, hidden until posted) and the users touch; `touch_user`;
  after_save jobs with Psych handlers (`clear_todo_list_cache`,
  `context_module_action`, `get_web_snapshot`, `update_body_word_count` under the
  `use_body_word_count` flag); version YAML in Rails' attribute order with
  TimeWithZone times (grade and submit prefixes); score statistics after course
  final scores (`ScoreStatisticsGenerator`, inline as `delay_if_production`);
  `BigDecimal`-exact score sums (was 9-decimal fixed point: 6.666636364 vs
  6.666636363636364); `attachment_ids` NULL unless the caller passes attachments
  (`SubmitHomeworkOpts.attachment_ids: Option`, 6 callers); new
  `content_participation_counts` from the pre-save count (Rails counts on the
  secondary, which can't see the save); `update_muted_status!` versions the
  assignment and touches its group. Tool-graded saves (grader < 0) skip the
  line item / lti result guards, as `update_line_item_result` skips them.
- `c1eca46e9ee` `grade_summary` stale score_statistics: refresh inline, render
  the rows read (was a fallback).
- `59af2c10d2d` AGS scores on an assignment's own line item: fallback removed
  (merged over lti-tail2's interim version, which kept the fallback and used a
  random request id).

## Gates
- Gate 1 (`rust/scripts/grading-callbacks/`, full row diffs incl. versions,
  stream items/instances, score_statistics, course_score_statistics, scores,
  auditor records, delayed_jobs, users.updated_at): `ags` 11/11, all Rust-served
  (no token, read-only scope, stranger + 7 grade writes); 3 runs on binary d,
  2 on HEAD 59af2c10d2d. Rails vs Rails differed only in `next_in_strand`
  (masked). `gs` 5/5. Before: 4/11 (binary a).
- Gate 2 (external vs rust): submissions_api 17/17 same failures,
  originality_reports 4/4 same, gradebook_history, gradebook_grade_edit,
  student_grades_page, grades_spec 0/0; speedgrader 2 rust-only failures from a
  fixture race (`index_settings_on_name`), rerun 67/67.
- Gate 3: speedgrader rerun 2325 rust / 0 proxied (other files' server log lost
  to a restart).
- Gate 4 (own target dir, stream item callback disabled): ags 4/11.

## Left / notes
- `grade_summary` teacher redirect: Rust alone writes a
  content_participation_counts row (pre-existing, same on the old binary).
- The page shell falls back ("LTI tools") whenever any tool exists in the DB.
- No check-suite spec covers AGS scores; gate 1 is the evidence.

## Cost
Rust +~1,300 lines (db +535 new files, ~800 changed) over 4 commits, plus
scripts. 6 release builds (~25 min each).
