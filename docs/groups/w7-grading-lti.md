# Wave 7: grading-lti (slot 13)

Window: 2026-11-25 20:30 to 00:15 UTC. The port and its gates took
about 1.5 h; landing the commit took about 2 h of retries against
concurrent commits.

## Done
- `course_json` `current_grading_period_scores` with grading periods
  (cp6: 14 fallbacks, all from `spec/apis/v1/courses_api_spec.rb`).
  Ports `relevant_grading_period_group`, `grading_periods?`,
  `weighted_grading_periods?`, `display_totals_for_all_grading_periods?`,
  the current period (minute-truncated compare, active only) and period
  scores. Still falls back: more than one active course-level group, or two
  current periods (Rails `detect` without ORDER BY).
  Shared change (serializers + db rows, backwards-compatible, own commit):
  landed in `4efbfe55a73`, which carries another worker's subject line
  ("submissions: serve checkpoint submissions in Rust") over my files
  and test plan; the concurrent commits crossed messages. The tree is right
  (verified per file), but the message is wrong. Rust lines: +191/-18 in
  4 files, plus 131 script lines.
  Period overrides (`current_period_override_*`, effective scores for
  students) were added after the gates ran, once `f48fca3` made override
  courses render. The parity setup has no override, so that branch has
  had no parity run.
  - Gate 1: `rust/scripts/grading-lti/http_diff_periods.sh` 24 of 24
    identical (course group, weighted term group, none, deleted current
    period; student, teacher, admin, outsider 403). A dropped 25th request,
    `/api/v1/accounts/self/courses`, differs only in the Link header
    (`self` vs id): pre-existing, not this group's.
  - Gate 2: `courses_api_spec.rb:275:2985:3027` 20 examples, 0 failures in
    external and rust modes.
  - Gate 3: 16 of 16 course API requests served="rust", 0 fallbacks.

## Not done (largest first)
- `POST /courses/:id/gradebook/update_submission` (39): every example
  grades, which needs `Assignment#grade_student` + GradeCalculator; nothing
  in Rust implements that yet (submissions_api#update falls back for the same
  reason, 258). Needs a dedicated grading-write port, not a 2 h slot.
- gradebook: grade_summary rubrics/originality (17), show with post_grades
  LTI tools (17); lti non-application display_type (23); pacing blueprint (28);
  `/api/lti/tool_settings` (17+6), `grading_rubrics` (12); the rest of
  fallbacks-by-area.tsv rows for these areas.

## Notes
- My commit-paths.sh-style temp-index retries lost the HEAD race about
  12 times (each guard build takes about 7 min).
- The commit guard breaks inside a linked worktree (GIT_DIR leaks into
  `git -C $wt apply --index`). I committed from the main repo with a temp
  `GIT_INDEX_FILE`, since the shared tree held another worker's uncommitted
  hunks in course.rs/lib.rs and stale staged files in the main index.
- Security: no authorization paths changed; outsider still gets 403.
