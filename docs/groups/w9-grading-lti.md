# Wave 9: grading-lti (slot 13)

Window: 2026-11-26 about 15:50 to 17:10 UTC.

## Done
- `GET /courses/:id/grading_rubrics` (12 unregistered in cp8): b2aa744c682
  (db queries), 7dfbb5bbe8e (lib.rs line), b5d6e36533c (route). Ports
  `rubric_contexts` (course + taught/concluded instructor courses +
  account chain, counted per context, ICU numeric collation) and, with
  `context_code`, `sorted_rubrics` as `as_json(methods: :context_name,
  include: :rubric)` with stringified ids. `optimized_grading_rubrics`
  is on in ci; both branches render the same JSON. Still falls back:
  `page`/`per_page` with the flag on (pagination), tied sort keys or
  duplicate rubric rows (Rails has no ORDER BY there), missing course
  (Rails renders its HTML 404 page).
- Gate 1: `rust/scripts/grading-lti/http_diff_rubrics.sh` 45 of 45
  identical (teacher, TA, admin, student and observer refused, logged
  out; 11 context codes incl. other, concluded, student-only, account,
  bogus, empty); 44 served by Rust, 1 proxied (missing course).
- Gate 2 (external vs rust, check-suite ids): assignments_rubrics_spec
  33/33 both; quizzes_teacher_regressions_spec 5/5 both.
- Gate 3: during the gate 2 rust run, grading_rubrics 9 served="rust",
  0 proxied.
- Gate 4 not run, for time.

## Not done (largest first)
- `POST /courses/:id/gradebook/update_submission` (39): grading write
  (`grade_student` + GradeCalculator); too big for this window.
- `lti non-application display_type` (23): needs a borderless layout
  in shared `page/`.
- gradebooks#show post_grades LTI (17), grade_summary rubrics (17),
  enrollments crosslist (13).

## Notes
- Security: authorization runs first (`read_rubrics`/`manage_rubrics`
  on the course, same as Rails); the context list only includes the
  user's own instructor courses and the course's account chain.
- No shared-file changes beyond the registered lib.rs line; no new deps.
- Rust lines: +505 (incl. 120 script lines). Built from a private
  worktree, since the shared tree holds other workers' edits.
