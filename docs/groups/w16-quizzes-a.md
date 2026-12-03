# w16 quizzes-a

Area: `rust/crates/web/src/routes/quizzes` (slot 7).

`Fallback(` count: 549 at start, 511 at a3fa754ff68.

## Changed

- 3263ef4664d: shared `quizzes/not_found.rs`. Covers Rails'
  `require_context` and `require_quiz` RecordNotFound pages, in the
  course layout and the plain layout. Also covers the
  `render_unauthorized_action` 401 page with the env the
  `before_action`s set: `rce_js_env`, the student view button,
  `legacy_math` on edit, no active tab on the quiz_submissions
  controllers, and no head cookie script when no js_env ran.
- 51697abfbfa: show, take, edit, statistics, moderate, read_only,
  submission_versions and quiz_submissions now serve:
  - the 404 for a missing quiz or course,
  - the deleted-quiz flash redirect,
  - the 401s.
  The commit message names only the 404s; it also includes the 401
  wiring.
- 93752d50c91: quiz history, the quizzes index and the submission
  log (quiz_submission_events#index) now serve:
  - their 404s and 401s,
  - the flash redirects: no submission, muted quiz, deleted quiz,
    and log auditing disabled.
- c5f1a63fe3e, c5257a5fbae: gate 1 harness in
  `rust/scripts/quizzes-a` (`nf.py`, `nf_setup.rb`).

## Gates

- Gate 1 (slot 7, HTTP plus DB row diff): every 404, 401 and 302
  case matches Rails, flash included, and Rust serves it. Cases
  cover teacher, student, outsider and logged out.
  The 23 diffs left are full 200 renders of live quizzes. They
  existed before this work, and these commits don't touch those
  code paths.
- Gate 2: 41 check-suite quiz spec files, 0 failures in both modes.
  For 93752d50c91 only Rust mode was rerun, since external mode
  doesn't use the Rust binary.
  `quizzes_show_assign_to_spec` failed once with a selenium error in
  the assign-to tray, then passed 19/19 on the rerun.
- Gate 4: with `active_tab` broken, 35 quiz-404 cases diff.
- Write-safety `check.py`: 0 fallbacks after a write.

## Left, and why

- The remaining 511 sites are spread over about 300 reasons,
  5 sites at most each. The biggest:
  - submission version YAML and quiz YAML decode,
  - question html link processing,
  - take POST preview and special parameters.
  Each of these needs its own port, not shared code.
- SIS-prefixed course ids (`sis_course_id:`) still fall back.
- Logged-out course 404s still fall back.
- The anonymous show page has no shell, so a missing quiz there
  still falls back.
- Debug builds overflow the tokio stack on the grading pages. Run
  gate 2 on the release musl build.
