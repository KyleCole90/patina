# Wave 11: grading-lti (slot 13)

Window: 2026-11-27 08:53 to 11:22 UTC (coding + all gates finished 11:03 UTC; remaining time drained the shared `commit-paths.sh` queue).

## Done (6 code commits, 110 cp10 requests moved)

1. `POST /courses/:id/gradebook/update_submission` (**39 reqs**):
   `ba7186b6532` (`gradebook: serve POST update_submission in Rust`).
   Ports `GradebooksController#update_submission(.json)` using `canvas_db::submissions_grading` for score, grade, excuse, and status updates; falls back before mutating on provisional grading, comments, attachments, discussion checkpoints, quiz submissions, and active LTI results.
   - Gate 1: `rust/scripts/grading-lti/http_diff_update_submission.sh` 12/12 identical (score, letter/percent, excuse/unexcuse, clear, custom status, late policy, student/outsider/anon refused), 12/12 `served="rust"`.
   - Gate 2: `excuse_assignment_spec.rb` 18/0 both (385s ext vs 424s rust); `gradebook_grade_edit_spec.rb` 44/0 both (405s ext vs 337s rust).
   - Gate 3: 2/2 `served="rust"` in `excuse_assignment_spec.rb`; 2 `served="rust"` + 8 expected `discussion checkpoints` + 2 expected `default_grade_for_missing` fallbacks in `gradebook_grade_edit_spec.rb`.

2. `Lti::IMS::ToolSettingController` (`/api/lti/tool_settings/:id.json` 17 GET + 6 PUT, `/api/lti/tool_proxy/.../tool_setting(.json)` 4 GET = **27 reqs**):
   `680528ccf72` (`lti: serve Lti::IMS::ToolSettingController in Rust`).
   Ports all 11 route patterns (`show`/`update`) with LTI 2 Bearer JWT & OAuth 1.0a auth, `bubble=all|distinct`, full & simple JSON-LD media types, and `LtiLink`/`ToolProxyBinding`/`ToolProxy` scoping.
   - Gate 1: `rust/scripts/grading-lti/http_diff_tool_settings.sh` 24/24 identical (all scopes, bubble modes, media types, PUT writes, 400/404, refused no-auth/bad-bearer/disabled-proxy/bad-oauth1), 24/24 `served="rust"`.
   - Gate 2: `spec/apis/lti/ims/tool_setting_api_spec.rb` 27/27 failures both (306s ext vs 34s rust; all 27 fail in external mode because the spec stubs controller/module methods in-process).
   - Gate 3: 27/27 `served="rust"`, 0 fallbacks.
   - **Gate 4 (negative control)**: broke `show_action` simple JSON response in `routes/lti/tool_settings.rs` to return `{"neg_control_broken":true}` -> `http_diff_tool_settings.sh` caught body diffs (`DIFF show_simple_bearer`, `show_by_resource_link`, `show_by_account_binding`, etc.) and exited 1; reverted -> 24/24 identical, exit 0.

3. `LTI 2 apps or plugin settings` + `grade_export` (**19 reqs**):
   - Shared `db/nav_tabs.rs`: `db/nav_tabs: narrow unported_tab_sources check` (queued immediately ahead of this report in the same batch; narrows `unported_tab_sources` to ignore `grade_export` and `canvadocs` plugin settings and only fall back for LTI 2 message handlers with `course_navigation` or `account_navigation` placements).
   - Gradebook: `0fff3a43caa` (`gradebook: port grade_export publishing flags in show`; computes `post_grades_feature` and `publish_to_sis_enabled` from `plugin_settings` `grade_export` `format_type == "instructure_csv"`, removing both `grade_export plugin enabled` fallbacks).
   - Gate 1: `rust/scripts/grading-lti/http_diff_lti2_plugins.sh` 6/6 identical (`gradebooks#show`, `assignments#show`, `wiki_pages#show` all `served="rust"` with `grade_export` + `canvadocs` + LTI 2 `post_grades` handler active).
   - Gate 2: `spec/selenium/grades/gradebook/gradebook_post_grades_to_sis_spec.rb` 20/13 ext vs 20/8 rust.
   - Gate 3: 229 `served="rust"`, 0 `LTI 2 apps or plugin settings` or `grade_export plugin enabled` fallbacks.

4. `routes/enrollments` section dates, crosslist/uncrosslist, deleted-course restore, `pagination_override_key_list` (5+5+3+2+2 = **17 reqs**):
   `51b3e73d543` (`enrollments: handle section dates and crosslist writes`).
   Recalculates `enrollment_states` on section date changes, ports `CourseSection#move_to_course` side effects (enrollments, `course_account_associations`, assignment overrides, discussion section visibilities, favorites, user account associations, assignment touch), restores deleted courses to `claimed` with `course_audit_records`, and checks `Source::Token` developer key ID against `pagination_override_key_list`.
   - Gate 1: `rust/scripts/grading-lti/http_diff_section_writes.sh` 8/8 identical (past/future date state recalc, crosslist with enrollments/overrides/visibilities/favorites, uncrosslist, uncrosslist restoring deleted course, refused student/outsider/anon; normalized per-course `calendar`/`uuid`), 8/8 `served="rust"`.
   - Gate 2: `spec/apis/v1/sections_api_spec.rb` 79/0 both (50s ext vs 136s rust).
   - Gate 3: 93 `served="rust"`, 1 unrelated `deleted course with a token` proxy.

5. `routes/outcomes_rubrics` `CanvasSanitize` descriptions (3+1), `sis_user_id` in `outcome_results` (2), `LiveAssessments::Assessment` outcome align (2) (**8 reqs**):
   `03fa7edfd03` (`outcomes_rubrics: sanitize HTML, sis_user_id, and align`).
   Uses `canvas_a11y::sanitize::clean_canvas` for outcome/group descriptions (falling back only when HTML contains `/files/` or `instructure_file_link` for `AttachmentAssociation` sync), resolves `sis_user_id:` scoped to `users_for_outcome_context`, and validates/aligns outcomes on `LiveAssessments::Assessment` creation.
   - Gate 1: `rust/scripts/grading-lti/http_diff_outcomes_sanitize.sh` 8/8 identical (HTML subgroup/outcome create+update, `sis_user_id`, live assessment align, refused student 403 / outsider 400), 8/8 `served="rust"`.
   - Gate 2: `assessments_api_spec.rb` 7/0 both; `outcome_groups_api_spec.rb` 99/1 both; `outcomes_api_spec.rb` 83/23 both; `outcome_results_api_spec.rb` 55/2/1p both.
   - Gate 3: `served="rust"` on all non-file-link sanitize, `sis_user_id`, and live-assessment align requests (only 3 file-link `attachment_associations` examples fall back).

## Cost Table

| Metric | Value |
|---|---|
| Wall-clock (UTC) | `2026-11-27 08:53` – `11:22` |
| Ruby+ERB lines covered (6 groups from `route-groups.md`) | 38,222 raw (23,111 code): `lti` 14,106 (8,505), `outcomes-rubrics` 11,154 (6,689), `gradebook` 5,848 (4,137), `enrollments` 3,136 (1,571), `grading-config` 2,314 (1,370), `pacing` 1,664 (839) |
| Rust lines added (6 commits) | +2,643 / -75 Rust (+3,820 / -75 total incl. Gate 1 parity scripts) |
| Shared-layer changes | `rust/crates/db/src/nav_tabs.rs` (`unported_tab_sources`, separate small backwards-compatible commit) |
| Blockers / slowdowns | (1) `debug_assert!` panic in `crates/policy/src/lib.rs:93` on `manage_admin_users` under debug builds (worked around via `--release` with `OPT_LEVEL=0 DEBUG=0`); (2) 20–48 min wait times on `/scratch/wt/commit.lock` before batch `commit-paths.sh`; (3) Postgres `TRUNCATE TABLE` I/O contention (`DataFileImmediateSync`, ~90–150s per rspec boot). |

## Remaining Targets & Leftovers (`/scratch/wave11-leftovers/grading-lti/`)

- **Draft leftovers (Gate 1 scripts + compiled DB helpers ready)**:
  - `target5_gradebook_csv/`: `POST /courses/:id/gradebook_csv` (6), `gradebooks#show` CSV attachment (4), `GET /courses/:id/gradebook/submissions_upload/:id` (4), `non-hash entry in column_data` (1).
  - `target6_resource_selection/`: `GET /courses/:id/external_tools/:id/resource_selection` (5).
- **Not started (cp10)**: `logout_service Rails.cache callback store` (4), `rubric clone on read-only/cross-context update` (4), `POST submissions_upload/:id` (2), `grading period routing 404` (2), `gradebooks#show unauthorized HTML` (2), `lti_apps master course restrictions` (2), `external_tool` update/estimated_duration (2+2), `turnitin_outcomes_placement` (2), `temporary enrollment destroy` (2), `role not found (BadRequest)` (1), plus 1s.
