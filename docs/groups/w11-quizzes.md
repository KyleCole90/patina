# Wave 11 — quizzes (slot 12)

| Start UTC | End UTC | Commits | CP10 Reqs Moved |
|---|---|---|---|
| `2026-11-27T08:53:16Z` | `2026-11-27T11:41:09Z` | `1e39c3c4561`, `93aa142e3cf` | ~93 |

## Commits & CP10 Targets
- `1e39c3c4561` (`quizzes: port classic quiz create, update, publish, ext`, ~38 CP10 reqs): `POST /courses/:id/quizzes` (10), `POST/PUT /courses/:id/quizzes/:id` (25), `POST .../extensions/:id` (2), `POST .../quizzes/{publish,unpublish}` (1).
- `93aa142e3cf` (`quizzes: port question_banks#show, moderate, fallbacks`, ~55 CP10 reqs): `GET /{accounts,courses}/:id/question_banks/:id` (21), `GET .../moderate` (3), `quizzes#show` concluded course student (10) & `file_upload_question` (2), `quizzes#take` no submission (8), `quizzes#edit` `return_to` (3), `quiz_questions` `existing_questions` (5) & `clean_canvas` HTML sanitization (3).

## Gate Results
- **Gate 1 (`http_diff.py`)**: 195/195 identical (Commit 1), 203/203 identical (Commit 2), including student/outsider 401/403 refusal checks.
- **Gate 2 (Check-suite Selenium, `rust` vs `external`)**: 274/274 `external` baseline 0 failures; `rust` mode 69/69 (Step 1: create/edit/publish/teacher/validate/modules) + 49/49 (Step 2: question_banks/account_admin/term_hierarchy/teacher_questions/restrictions) + 15/15 (moderate/teacher) = 133/133, 0 failures.
- **Gate 3 (`served="rust"`)**: 432 rust / 31 proxy (Step 1), 427 rust / 18 proxy (Step 2); `POST /quizzes` 2/2, `POST /quizzes/:id` 3 rust, `POST /extensions/:id` 2/2, `POST /publish` 1/1, `GET /accounts/:id/question_banks/:id` 14/14, `GET /courses/:id/question_banks/:id` 6/6 auth, `GET /quizzes/:id` 16/16, `GET /quizzes/:id/edit` 15/15, `POST /questions` 10/10, `GET /moderate` 3/3.
- **Gate 4 (Negative control)**: Mutating `quiz.title` in `classic_quizzes_create_action` failed Gate 1 (`194/195`, `FAIL classic_quiz_create_teacher`, exit 1); reverting restored 195/195.

## Shared-Layer Changes & Remaining Targets
- **Shared-layer changes**: None outside `crates/db/src/quizzes_store.rs` (owned by quizzes).
- **Remaining CP10 targets**: `POST /courses/:id/quizzes/:id/submissions` (26), `?preview=1` mode across `show`/`take`/`backup` (36), `quizzes#take` restricted quiz IP/access_code (17), `quiz_statistics` aggregate JSON (10), `quiz results` complex question types (9), `quizzes#show not visible` redirect+flash (7), `POST/PUT .../submissions/:id` manual scoring (6), `POST .../submission_users/message` (2).
