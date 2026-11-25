# Wave 7: quizzes (slot 12)

Start 2026-11-25 20:29 UTC, end 21:35 UTC. Opus (medium).

## Done
- `cc2b663e778` quizzes: port closed grading period delete right.
  `eval_quiz_rights` now takes the request clock and ports
  `Quiz#due_for_any_student_in_closed_grading_period?` (quiz due_at unless
  only_visible_to_overrides, active quiz overrides, `has_overrides?` including
  module overrides, `GradingPeriod.for(course)`). This removes the
  `quiz delete closed grading period check` fallback (19 requests at cp6,
  all in quizzes_api_spec). Signature change is inside `routes/quizzes/` only.

## Gates (binary: HEAD 107046b85ad + this change, private worktree)
1. `SLOT=12 rust/scripts/quizzes/http_diff.sh`: 110/110 identical. New
   requests: a course with a closed and an open grading period. Teacher GETs
   the index and 5 quizzes (due in closed period, in open period, no due date,
   override in closed period, only_visible_to_overrides with an open
   override), and a refused DELETE of the closed-period quiz (403 in both).
2. quizzes_api_spec check-suite ids (109): external 109/109, rust 109/109.
3. 0 `closed grading period check` fallbacks in the Rust log during gates 1
   and 2. The gp requests were served="rust".
4. Negative control not run (time).

## Remaining (largest first)
- Unregistered: `POST .../questions` (32), `.../submissions` (25), classic
  `POST /courses/:id/quizzes/:id` (25), `history` (25), submission files (12),
  `POST /courses/:id/quizzes` (10). The wave 6 drafts in
  `/scratch/wave6-cancelled/quizzes/` still don't compile.
- Fallbacks: `quizzes#show completed submission results` (29, needs the
  `_quiz_submission_results` view for every question type), take/show
  special query params (`preview`, `headless` etc., 14+9+8; preview writes a
  preview submission), restricted take (11+6), statistics math (10), edit
  master course (7), and the smaller ones in cp6 `fallbacks-by-area.tsv`.

## Notes
- No security changes. The delete right can only narrow: a teacher with
  closed-period work is refused as in Rails, and account admins skip the check.
- No shared-code commits, no new dependencies. No leftovers.
- Slowed by: shared tree broken by another worker's uncommitted serializers
  edits (built in a private worktree), and the index lock queue (committed
  via a private GIT_INDEX_FILE).
