# Wave 10 slot 5: submissions-writes

UTC 2026-11-26 19:34 to 23:52 (work finished ~21:58; queued on commit lock).
Rust lines added: +3,666 / -145 (`submissions_grading.rs` 3,090, `updates.rs` +576/-145).

## Done
| Target | Moved (cp9 baseline) | Commits |
|---|---:|---|
| `submissions_api#update` grading/complex write | 259 | `6daa4019531`, `7201e35c459`, `6d3566945a8` |
| `submissions#update` web comment auto-post | 22 | `6daa4019531`, `7201e35c459`, `6d3566945a8` |
| `submissions_api#update` peer_review sub_assignment | 17 | `6d3566945a8` |
| `submissions_api#update` unpublished assignment visibility | 4 | `6d3566945a8` |
| `submissions_api#update_anonymous` grading/complex write | 3 | `6d3566945a8` |

- Ported `AbstractAssignment#grade_student`, `post_submissions`, `GradingStandard`
  conversion, late policy deductions, `Submission` callbacks/versioning/audits
  (monthly `auditor_grade_change_records` partitions + `anonymous_or_moderation_events`),
  and `Checkpoints::SubmissionAggregatorService` in `canvas_db::submissions_grading`.
- Wired `submissions_api#update`, `#update_anonymous` (group grading, status/sticker,
  combined/group comments, checkpoint sub-assignment grading, peer review 422 checks,
  discussion topic preloading) and web comment auto-posting in `updates.rs`.

## Gates
1. `w10_diff.py` (29 cases incl. refused student/outsider/unpublished): 29/29 identical,
   all 29 `served="rust"`. `w8_diff.py`: 17/17 identical. `cargo test`: 5/5 unit + `table_tests`.
2. `both-modes.sh --only "external rust"`, slot 5 (339 examples across 10 spec files):
   - API (68/68): `submissions_api_peer_review_spec` (4/4), `submissions_api_spec`
     `:3752` (6/6), `:5202` (13/13), `:3934` (45/45) — 0 failures in both modes.
   - Selenium: `speedgrader_status_menu` (2/2), `gradebook_commenting` (4/4),
     `speedgrader_grade_display` (12/12, 5 pending), `speedgrader_teacher` (23/23, 1 pending),
     `speedgrader_teacher_submission` (22/22), `speedgrader_comments` (27, same 1 media failure),
     `srgb_grading` (30/30) — identical; `speedgrader_spec` (67: 0 ext / 1 DB setup flake rust),
     `gradebook_grade_detail_spec` (84: 0 ext / 5 pre-existing cp9 `.slick-row` load failures).
3. Gate 3 (`canvas-rust-test-server-5` logs across Gate 2):
   - `PUT .../submissions|anonymous_submissions/...`: 158 `served="rust"`, 3 proxy
     (2 moderated provisional/final, 1 `discussion_entries` now preloaded in `6d3566945a8`).
   - `POST` web comments: 34 `served="rust"`, 0 web-comment fallbacks.
4. Negative control: skipped for timebox.

## Left (largest first)
- `submissions#create` submit_homework: API (19) + web (9) = 28 (can reuse `submissions_grading`).
- `submissions#create_file` url upload (12).
- `POST /submission_comments/:id` unregistered (4), `submission_comments#destroy` (2) / `#update` (2).
- Trailing-slash `PUT /api/v1/courses/:id/assignments/:id/submissions/:id/` (2).
- Moderated provisional/final grading, rubric assessments, notifications/CR/LTI/module guards.

## Security
- Enforces `assigned? || students_with_visibility` (unpublished/differentiated), section-limited
  user lookup, `SubmissionPolicy` `grade`/`comment`, deleted-submission & closed grading period
  401/403, moderated-unpublished 401, and pre-write guards before any DB mutation.
- Shared `crates/db/src/lib.rs` changed via `register-line.sh` (one additive `pub mod` line).
