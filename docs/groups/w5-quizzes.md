# Wave 5 worker: quizzes (slot 10)

Gemini started this worker. A quota error cut it off about 2h20m into the run, before it made any commit. Opus took over from the uncommitted tree (22:00 to 01:00 UTC, 2026-11-24/25). Opus kept the leftovers because they built on HEAD and matched Rails in both modes. Opus wrote no new handlers.

## Commits
- `53031bef077` quizzes: port classic quiz pages and API writes. This holds Gemini's code: show, edit, take (GET and POST), take/questions, submission_versions, submissions/backup, record_answer, `POST /api/v1/courses/:id/quizzes.json`, POST quiz submissions, and POST submission questions.
- `quizzes: fall back on edit page return_to` (security). The leftover code passed any `/`-prefixed `return_to` through as the cancel URL, so a value like `/\evil.host` got through. Rails rebuilds the URL on the request host. A request that has `return_to` now goes to Rails (3 requests at cp4).
- No changes to shared code.

## Requests moved
These counts come from the Rust server logs over the 22 spec files run in gate 2. Before (cp4), each of these routes was unregistered and proxied, so 0 were served by Rust.
| target | rust | proxied |
|---|---:|---:|
| GET /courses/:id/quizzes/:id | 99 | 168 |
| GET .../edit | 121 | 28 |
| GET .../take, POST .../take | 52, 50 | 54, 31 |
| GET .../submission_versions | 62 | 1 |
| POST submissions/backup, record_answer | 12, 16 | 13, 8 |
| POST /api/v1/quiz_submissions/:id/questions | 60 | 3 |
| POST /api/v1/courses/:id/quizzes/:id/submissions | 18 | 15 |
Across all quiz paths in these runs, Rust served 1140 requests and proxied 923.

## Gates (final binary = HEAD 53031bef077 + return_to fix)
1. `SLOT=10 rust/scripts/quizzes/http_diff.sh`: 89/89 identical. This covers reads, writes on twin fixtures, HTML markers, and SEC probes (a student refused create, another student's answer POST, and the edit page; an outsider refused take).
2. 22 spec files run in both modes (3 quiz API files and 19 selenium files: the quiz files, da_quizzes, and context_modules_progressions). Rust mode has 0 failures that the external run doesn't also have. Failures in both modes: quizzes_api 5, quiz_submission_questions 2, quiz_submissions 2, quiz_submission_files 2. question_creation (external 19, rust 2), create_quiz_teacher (external 4, rust 1) and question_html_answers (external 8, rust 0) fail on a "canvas-rce-api" JS error, mostly in external mode. Rust's edit page evidently skips the RCE fetch that Rails's page makes; page/rce.rs is owned by page-shell. question_creation is not in the check suite.
3. Served-by-Rust counts are in the table above. Top fallbacks: quiz delete closed grading period (45), quizzes_api update grading_periods/master_course (30), complex update field (27), historical attempt (27), take special query param (26), show completed-submission results (26), take restricted quiz (21).
4. Changing the edit page's `id="quiz_title"` made 3 quizzes_restrictions_teacher examples fail (:120, :133, :146), and the change was reverted. An earlier break of `#take_quiz_link` was not caught: student show pages fall back in the page shell ("first badge count for a student").

## Still a fallback, and why
- `POST /api/v1/courses/:id/quizzes` without `.json` (93 requests): courses.rs owns the bare path. Rust registers create only on `.json`.
- `POST /courses/:id/quizzes/:id` (classic update, 43): not ported.
- Student show pages: page-shell badge-count fallback.
- The named reasons listed under gate 3. Each is an input the port does not model.
- The automated review flagged that cant_go_back lets a client send `_question_N_read` keys. This matches Rails: `backup_submission_data` merges the raw params the same way. It was left as is for parity.
