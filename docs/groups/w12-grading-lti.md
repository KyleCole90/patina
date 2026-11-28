# Wave 12: grading-lti (slot 13)

2026-11-27 14:50 to 2026-11-28 ~06:30 UTC. About 64 cp11 proxied requests moved (the 19 legacy rubric ones were closed by slot 17's `945346868ce`).

## Commits (cp11 requests moved)
- `ebae206b5c2` (shared db `grade_student_as`) + `e035ce5812d` default grade for a missing submission (6); `78312e2d55c` lti `resource_selection` (5 unregistered) and the `context_label`/contact email launch params
- `6036696cd8b` grading period routing 404 (2); `21fda69e42c` temporary enrollment destroy (2); `1b0cd446eb7` external tool `message_settings` (4); `14accb2a6f3` rubric clone on shared rubrics (4); `796c1153c57` lti_apps blueprint restrictions (2)
- shared `01350448630` + `914e6882004` (`ensure_provisional_grade` visible to the crate), `47a591df23a` and `8b800b9aec1` (db provisional submission save)
- `ee35de1da34` gradebook: discussion checkpoints (10), provisional grades by graders (4 of 9), `submissions_upload` page (4 unregistered); `71984cf1698` keeps the versions a provisional save creates
- `9033e9ceeaf` enrollments: numeric pagination (2), enroll with notify (1), deleted course 404 for tokens
- `aad39c95e0a` outcomes_rubrics: format_message (1), account rubrics in rubrics#index (1), grading association replacement (1), `assessment_requests` json
- `f2990bc7a8b` lti: logout service (4), tool proxy nav cache (1), ims/authorize reg_key (1), all because `Rails.cache` is `:null_store` in test (gated on test mode); `context_module_id` (1), `$Canvas.logoutService.url` (1), plagiarism ADHOC due dates (1), mock_lti login (2), authorize_redirect (2), empty lti_registrations list (1)

## Gates
- Gate 1 (`rust/scripts/grading-lti/http_diff_*.sh`, final runs on HEAD `0517393e798`): update_submission 18/18, provisional 15/15, deleted_course_token 8/8, rubric_format 10/10, rubrics_index_xctx 2/2, rubric_replace 4/4, numeric_pagination 7/7, submissions_upload 8/8, mock_lti 5/5, plagiarism_overrides 12/12, lti_registrations 4/4, rubric_clone 3/3, resource_selection 10/10, period_404 19/19, temp_destroy 4/4, lti_apps_mc 6/6, tool_msg_settings 6/6. Allowed: crumb hrefs (the Rust layout writes `/` as `&#x2f;`), sub-assignment lists sorted by tag (no ORDER BY in Rails), twin ids masked.
- Gate 2, both modes, 0 failures in Rust mode: gradebook_grade_edit 44, srgb_grading 30, excuse_assignment 18, gradebook 54, moderated_marking 30, speedgrader_moderated_grading 9, speedgrader_anonymous_moderated_marking 11, moderate_submissions_with_graded_rubrics 1, sections_api 79, enrollments_api 221, custom_gradebook_column_data_api 17, rubrics_api 66, assignments_rubrics 33, logout_service 4, tool_proxy_api 10, authorization_api 12, context_modules_external_tools 4, plagiarism_assignments_api 11, asset_processor 2, content_migrations 20 + 18, grading_periods_api 5, temporary_enrollment 5, blueprint_external_tools 1, external_tools_api 55.
- Gate 3: gate 9: 2553 Rust / 58 proxy; gate 17: 990 / 19, the proxied ones being the blockers and open items below. Gate 4: inverting lti_apps' master `restricted_by_master_course` made its diff 4/6; reverted, 6/6.

## Blockers
- BadRequest (`role not found` 1, non-hash `column_data` 1): Rails writes an ErrorReport with a Ruby backtrace and returns `error_report_id`; the empty `column_data` 400 now falls back too. lti_apps bookmarked pages (4): ICU `ucol_getSortKey` bytes. turnitin_outcomes_placement (2): external Turnitin job. `/api/lti/authorize` (2): Rails 500 + error report.
- Other areas: gradebooks#show unauthorized HTML (2, page-auth slot 16); routing 404 pages (4, page-shell slot 3).

## Not done (portable; notes in /scratch/wave12-leftovers/grading-lti/)
Moderator provisional grades (5: `permits_moderation?` also sets grader/excused); GradebookExporter (6 + 4); submissions_upload POST (2); outcome description attachment associations (3); grade_summary checkpoints (1); eula_launch (1, LTI 1.3).

## Cost
Ruby covered 38,222 raw / 23,111 code lines. Added +1,740 / -155 Rust and +1,865 script lines. Shared changes: `submissions_grading.rs` (`grade_student_as`, `save_provisional_grade_submission(_as)`), `submissions/updates.rs` + `submissions.rs` visibility. Slowdowns: cargo-slot queues (up to 30 min), two overlapping gates once contaminated each other (gate2.sh now flock-guarded), shared `git stash` across worktrees.
