# Wave 10: quizzes (slot 12)

Gemini 4 Neon, ~2.5 hours.

## Done
- `dc6ae005016` — `quizzes: port completed show results and history page`
  - `quizzes#show` completed submission results (31 CP9 fallbacks) + `GET /courses/:id/quizzes/:id/history` (25 CP9 unregistered) = **56 CP9 requests**.
  - Renders full graded/pending/hidden results (score summary, attempt history sidebar, question-by-question answers, teacher grading form + headless SpeedGrader mode) with strict `hide_results` / `show_correct_answers` censoring.
- `2ddba5d2d45` — `quizzes: port submission files preflight and stats page`
  - `POST /api/v1/courses/:id/quizzes/:id/submissions/self/files(.json)` (12 CP9 unregistered) + `GET /courses/:id/quizzes/:id/statistics` (4 CP9 unregistered) + `time_spent` `.round()` parity fix = **16 CP9 requests**.
- `490b0fd844c` — `quizzes: port quiz question create and update routes`
  - `POST /courses/:id/quizzes/:id/questions` (32), `PUT/POST/DELETE /courses/:id/quizzes/:id/questions/:id` (8), `POST /api/v1/.../questions(.json)` (1), `PUT /api/v1/.../questions/:id` (1) = **42 CP9 requests**.
- `ee0517621d2` — `quizzes: port question banks and assessment questions`
  - 15 routes across `QuestionBanksController` & `AssessmentQuestionsController` (course/account/user index HTML/JSON, questions list with `default_per_page: 50`, create/update/destroy, bookmark/unbookmark, move/copy questions, assessment_questions CRUD with versioning) = **72 CP9 requests**.

Total moved: **186 CP9 requests** (across 4 commits).

## Gates
1. Target 1 (`dc6ae005016`):
   - Gate 1 (`http_diff.sh`): all 12 new Target 1 cases identical (3 completed/hidden/pending `quizzes#show`, 1 `SEC hidden quiz results censoring` with 0 leaks, 8 `quizzes#history` cases including teacher graded/headless/pending, student own/hidden, student2/outsider 401, anon 302). (6 pre-existing `submissions_index_*` `time_spent` rounding diffs fixed in Target 2.)
   - Gate 2 (`both-modes.sh`): 17/18 identical across 5 specs (`quizzes_take_quiz_student_spec` 3/3, `quizzes_taking_spec` 3/3, `quizzes_observer_spec` 2/2, `quizzes_grading_student_spec` 4/4, `speedgrader_quiz_submissions_spec` 5/6 rust vs 6/6 external). The single `speedgrader_quiz_submissions_spec.rb[1:5]` failure is a pre-existing panic outside quizzes in `routes/submissions/reads.rs` (`no canvas_policy::facts::Account rule names manage_admin_users` on `GET /api/v1/courses/:id/assignments/:id/submissions/:id.json?include[]=submission_history`) after our `quizzes#history?score_updated=1` served 200.
   - Gate 3: 13 `served="rust"` `quizzes#show` + 8 `served="rust"` `quizzes#history` (0 history fallbacks; only 3 intentional `regraded submission` show fallbacks).
2. Target 2 (`2ddba5d2d45`):
   - Gate 1 (`http_diff.sh`): **157/157 identical** (all 6 prior `time_spent` diffs fixed + 4 `submissions/self/files` incl. refused outsider/draft/anon + 4 `quizzes#statistics` incl. refused student/outsider/anon).
   - Gate 2 (`both-modes.sh`): **15/15 both modes** (`quiz_submission_files_spec` 8/8, `quizzes_stats_spec` 5/5, `canvas_quizzes_spec` 2/2).
   - Gate 3: `GET .../statistics` 4/4 `served="rust"` (0 fallbacks); `POST .../submissions/self/files` 2/2 direct file preflights `served="rust"` (6 `upload via url` intentionally delegated to `files_api::upload_preflight` fallback).
3. Target 3 (`490b0fd844c`):
   - Gate 1 (`http_diff.sh`): **164/164 identical** (web create/update + API create/update + `questions_rails_read_after_crud` + refused student1 403 on web & API; verified `Pragma: no-cache` / `Cache-Control: no-store` on web routes, `AssessmentQuestion` `context_id`/`context_type` bank delegation, and `aq.name` preservation on update).
   - Gate 2 (`both-modes.sh`): **31/31 both modes** (`quizzes_teacher_questions_spec` 9/9, `quizzes_question_creation_regressions_spec` 5/5, `quiz_questions_api_spec` 17/17).
   - Gate 3: 11 `served="rust"` in Selenium + 6/6 in Gate 1 (only 3 intentional `quiz_questions html sanitization` fallbacks when rich HTML tags are submitted).
4. Target 4 (`ee0517621d2`):
   - Gate 1 (`http_diff.sh`): **183/183 identical** (course/user index HTML+JSON, bank create/update/destroy, bookmark/unbookmark + `SEC qb_bookmark_outsider_refused` 403, AQ create/update/destroy, bank questions pagination + `Link` header, copy questions, refused student1/outsider 403).
   - Gate 2 (`both-modes.sh`): **34/34 both modes** (`quizzes_question_banks_spec` 13/13, `account_admin_question_bank_content_spec` 13/13, `account_admin_question_banks_spec` 4/4, `sub_accounts/question_banks_spec` 4/4).
   - Gate 3: 20/20 `served="rust"` in Gate 1 (0 fallbacks) and `served="rust"` across all course/account bank & AQ routes in Selenium (only `GET /users/:id/question_banks` HTML and `question_banks#show` HTML remain intentionally proxied).

## Security Notes
- **Hidden results censoring** (`quizzes#show` & `quizzes#history`): verified `SEC hidden quiz results censoring` in `http_diff.py` — when `hide_results == "always"` (or `until_after_last_attempt` with attempts remaining), question text and answer text are never rendered to students.
- **Cross-course Bookmark IDOR fixed** (`question_banks.rs`): the Wave 6 draft checked `ctx.can_update_bank()` on the URL's context instead of `@bank.context`. Fixed `bank_bookmark_action` to resolve and authorize strictly on `bank.context_type`/`bank.context_id`, matching Rails (`skip_before_action :require_context` + `authorized_action(@bank, @current_user, :update)`), and verified with `SEC qb_bookmark_outsider_refused` in `http_diff.py`.
- **`_method` form tunneling**: all `POST` item endpoints (`web_questions_post_item`, `course/account_bank_post_item`, `course/account_aq_post_item`) verify `application/x-www-form-urlencoded` or `multipart/form-data` Content-Type before reading `_method` (matching `Rack::MethodOverride`).
- **Master course guards**: all quiz question and question bank/AQ write handlers fall back on master-course courses.
- **Versioning & DB completeness**: `AssessmentQuestionsController#create`/`#update` insert `versions` rows (`versionable_type = 'AssessmentQuestion'`) so `AssessmentQuestion.find_or_create_quiz_questions` sees updated version numbers; `assessment_questions.context_id`/`context_type` left NULL matching Rails delegation to bank; `%7B%7B%20id%20%7D%7D` URL encoding in blank bank template matches Rails `context_url` for `question_banks.js`.

## What's Left
- Classic quiz web writes (`POST /courses/:id/quizzes/:id` 25, `POST /courses/:id/quizzes/:id/submissions` 24, `POST /courses/:id/quizzes` 10, `POST .../extensions/:id` 2, `POST .../publish` 1): audited draft saved in `/scratch/wave10-leftovers/quizzes/classic_writes.rs` (plus DB helpers in `t5-db.rs`); classic edit XHR returns full raw ActiveRecord `as_json(include: { assignment: { include: :assignment_group } })` and graded submissions trigger `SubmissionLifecycleManager`/gradebook hooks.
- `quizzes#take` & `quizzes#show` preview mode (`?preview=1`: 31 reqs) and `quizzes#take` restricted/no-submission fallbacks (25 reqs).
- `question_banks#show` HTML (`GET /accounts/:id/question_banks/:id` 14 + `GET /courses/:id/question_banks/:id` 7 = 21 reqs): requires `ROOT_OUTCOME_GROUP`, `mastery_scales_js_env`, `rce_js_env`, and `shared/find_outcome`.
- `quiz_statistics` aggregate JSON calculation (10 reqs), `quizzes#show`/`#edit`/`#index` master-course & module-item fallbacks, `quizzes#moderate` (3 reqs), `submission_users/message` (2 reqs), `submissions#update` score grading (6 reqs).
- Non-quiz bug observed during Gate 2: `routes/submissions/reads.rs` panics on `GET /api/v1/courses/:id/assignments/:id/submissions/:id.json?include[]=submission_history` (`no canvas_policy::facts::Account rule names manage_admin_users`).
