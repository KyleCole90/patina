# Wave 8: quizzes (slot 12)

Start 2026-11-26 10:45 UTC, end 13:20 UTC. Opus (low).

## Done
- `26be0059c95` web `GET /courses/:id/quizzes/:id/submissions/:id`
  (`quiz_submissions#show`): 302 to `history?user_id=` with Rails'
  no-store/no-cache headers, after `require_user` and the submission's
  `:read` right (owner, `review_grades`, observer). Unregistered at cp7: 2.
  HTML 401/404 and the anonymous login redirect fall back (named reasons).
- `3145a3f2ac6` `GET .../submissions/:id/log` (`quiz_submission_events#index`):
  full page (title, 4 crumbs, ENV quiz/questions/submission/events urls,
  `can_view_answer_audits`, bundles). `:view_log` = course `manage_grades`.
  Unregistered at cp7: 7. Refusals and the auditing-disabled flash redirect
  fall back.
- `7fcac93c6c1` trailing-slash twins `GET /courses/:id/quizzes/` and
  `/courses/:id/quizzes/:id/` on the existing index/show handlers (Rails
  routes both the same). Unregistered at cp7: 4 + 1.

## Gates (private worktree, HEAD 26be0059c95 + these changes)
1. `SLOT=12 rust/scripts/quizzes/http_diff.sh`: 122/122 identical. New:
   6 show requests (teacher, owner, other student refused, outsider
   refused, missing, anonymous) and 6 log requests (teacher x2, section TA,
   student refused, outsider refused, auditing-disabled course). Log pages
   compare ENV, title, crumbs, bundles after HTML-unescaping. One earlier run
   had 2 `time_spent` diffs (Rails 1, Rust 0) in `submission_users`/section TA
   index: sub-second setup timing, pre-existing, passed on rerun.
   Slash routes: ad hoc check, Rust slash == Rust no-slash page bits.
2. external vs rust: da_quizzes 21/21 both, quizzes_log_auditing 6/6 both,
   canvas_quizzes 2/2 both, quizzes_student 16/16 both.
3. served="rust": show 6 (2 from specs), log 10 (7 from specs); proxies
   only for the refusal/flash cases the diff sends on purpose.
4. Negative control not run (time).

## Found, not fixed
- The existing Rust quizzes index page differs from Rails in ENV:
  `FLAGS.question_banks` (Rails true, Rust false on the parity course) and
  `URLS.new_quiz_url` (Rails path, Rust absolute); show page differs in
  `QUIZ` and `context_rubric_associations_url` (path vs absolute URL).
  The http_diff HTML check only compares markers, so it never caught this.

## Remaining (largest first)
Unregistered: `POST .../questions` (32), `POST .../submissions` (26; needs the
full `complete` path, which the API also still falls back on), classic
`POST .../quizzes/:id` (25), `history` (25; needs `_quiz_submission_results`),
submission files (12), `POST /courses/:id/quizzes` (10), question updates (8),
statistics/moderate pages (4+3). Fallbacks: as in w7-quizzes.md.

## Notes
- No shared-code changes, no new deps. Reused `modules::redirect_302`.
- Security: both handlers check Rails' rights before any output; refusals
  are proxied to Rails, so nothing new is shown to refused users.
- Slowed by: shared tree not compiling (another worker's profile_api.rs),
  commit-guard queue (one commit attempt killed after 30 min).
