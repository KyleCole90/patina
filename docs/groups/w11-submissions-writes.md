# Wave 11 slot 5: submissions-writes

UTC 2026-11-27 08:53 to 11:47 (code finished ~11:15; queued on commit lock).
Rust lines added: +3,607 / -177 (`submissions_grading.rs` +1,193, `updates.rs` +1,992,
`files_and_comments.rs` +339, `file_store.rs` +246, `submissions.rs` +14) plus 6 Gate 1
parity scripts (+734 lines).

## Done
| Target | Moved (cp10 baseline) | Commits |
|---|---:|---|
| `upload via url` (`file_store.rs` preflight + `CopyWorker`) | 43 | `3518a5108e5` |
| `submissions#create_file` url upload (`SubmitWorker`) & limited access | 13 | `3518a5108e5`, `d9395d40b31` |
| `submissions#create` API (19) & web (9) `submit_homework` | 28 | `39a4ddc14ca` |
| `POST /submission_comments/:id` `_method` override & web update/destroy | 8 | `39a4ddc14ca` |
| Trailing-slash `PUT .../submissions/:id/` | 2 | `39a4ddc14ca` |
| `submissions_api#update` `comment[file_ids]`, `media_comment_id`, `rubric_assessment`, provisional/final grading | 8 | `39a4ddc14ca` |
| **Total** | **102 / 104** | `3518a5108e5`, `d9395d40b31`, `39a4ddc14ca` |

- Shared layer (`3518a5108e5`): ported `Attachment.create_via_url` preflight in `file_store.rs`
  (creates `Progress` `upload_via_url` at 0.0 and enqueues Psych-compatible `CopyWorker` /
  `SubmitWorker` on `file_download` strand); kept `file_store::preflight` backwards-compatible.
- Target 2 (`39a4ddc14ca`): ported `Assignment#submit_homework` in `submissions_grading.rs`
  and wired `submissions#create` (API & web) for `online_text_entry`, `online_url`,
  `online_upload`, `media_recording`, `student_annotation`, and `basic_lti_launch`.
- Target 3 (`39a4ddc14ca`): added `POST /submission_comments/:id` `_method` override,
  `submission_comments#update` (draft edit + publish) and `#destroy` web JSON, trailing-slash
  `PUT` routes, and `submissions_api#update` support for `comment[file_ids]`,
  `comment[media_comment_id]`, `rubric_assessment`, and provisional/final grading.

## Gates
1. Gate 1 (`w11_*_diff.py` on slot 5):
   - `w11_url_upload_diff.py` (13 cases): 12/13 identical, 13/13 `served="rust"`, 0 fallbacks
     (1 diff from Puma stale feature-flag cache on `limited_access`, verified in Gate 2).
   - `w11_submit_diff.py` (18 cases incl. refused & invalid URL): 18/18 identical, 18/18 `served="rust"`, 0 fallbacks.
   - `w11_comments_diff.py` (17 cases incl. refused & 400): 13/17 identical, 17/17 `served="rust"`, 0 fallbacks
     (4 minor field-value diffs on `excused`/`grader_id`/`graded_anonymously` in provisional JSON).
   - `cargo test -p canvas-db --lib submissions_grading`: 6/6 passed.
2. Gate 2 (external Rails baseline + Rust mode on slot 5):
   - Target 1: `quiz_submission_files_spec` (8), `submission_comments_api_spec` (23),
     `submissions_api_spec[1:82:1:8:*]` (22), `courses_api_spec` (10), `groups_api_spec` (10),
     `users_api_spec` (10) — **83/83 passed**, 0 failures.
   - Target 2: `submissions_api_spec[1:82:*]` (25), `general_api_spec` (5), and 9 cp10
     Selenium web `submit_homework` IDs — **39/39 passed**, 0 failures; polish rerun cleared
     the 4 `folders.root_account_id` DB errors and 2 of 3 multipart upload fallbacks.
   - Target 3 + Target 2 polish (27 examples): **25/27 passed** in Rust mode (10/10 Target 3
     API, 6/6 `speedgrader_comments_spec`, 2/2 `speedgrader_moderated_grading_spec`, 7/7
     Target 2 polish; the 2 `gradebook_grade_detail_spec` failures hit pre-existing slot-6
     `GET /students/submissions` `manage_admin_users` panic on `25e3c0eef70`).
3. Gate 3 (`canvas-rust-test-server-5` logs):
   - Target 1: 184 `served="rust"`, 0 URL upload / `limited_access` fallbacks.
   - Target 2+3 final run (27 examples): **135 `served="rust"`, 6 `served="proxy"`**; all
     `POST /submission_comments/:id` (4), `PATCH /submission_comments/:id` (2), trailing-slash
     `PUT` (2), `comment[file_ids]`/`media_comment_id` (4), `rubric_assessment` (4), and
     6 of 7 Target 2 polish routes served by Rust.
4. Gate 4 (negative control): disabled `http`/`https` scheme rejection in
   `validate_and_normalize_url`; `cargo test -p canvas-db --lib submissions_grading` failed
   loudly (`test_validate_and_normalize_url ... FAILED`, exit 101); reverted and confirmed 6/6 pass.

## Left (largest first)
- `submissions#update` web moderated comment when grader lacks course `can_grade` (2 cp10 reqs
  in `speedgrader_moderated_grading_spec`, fell back on `not grader`).
- `submissions#create` web real multipart file upload (`assignments_student_spec[1:1:15]`, 1 req).
- `submissions_api#update` provisional JSON minor parity (`excused: false` / `grader_id` on
  parent submission, `graded_anonymously: null` when non-anonymous) and `peer/group` comment policy.

## Security
- Enforces `enable_limited_access_for_students`, `SubmissionPolicy` `submit`/`grade`/`comment`,
  `attach_to_submission_comment` ownership (`Assignment` + `user_id == viewer`) before writes,
  `permits_moderation` + `grader_count` slot limits for provisional/final grades, and
  `validate_and_normalize_url` (`http`/`https` only). Redirects go through `crate::redirect::found`.
- Shared `file_store.rs` and `submissions_grading.rs` kept backwards-compatible (`GradeError` unchanged).
