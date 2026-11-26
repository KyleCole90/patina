# Wave 10: grading-lti (slot 13)

Window: 2026-11-26 19:36 to 23:38 UTC (coding + tests finished ~21:55 UTC;
remaining time drained the shared `commit-paths.sh` queue).

## Done (12 commits, 102 cp9 requests moved)

1. Shared `page/` layout prep: `22db12d9226` (`page: add borderless_lti layout support`).
   Backwards-compatible `Page.borderless_lti`, `borderless_lti.html` template,
   and dynamic `active_context_tab` preservation via `page.env`.

2. `lti non-application display_type` (23) + `borderless_lti layout` (6) = **29 reqs**:
   `c082a2cfc19` (`lti: port borderless_lti and sessionless_launch HTML`).
   Ports `display=borderless` on `external_tools#show` and course/account
   `sessionless_launch` HTML via `Page.borderless_lti`.
   - Gate 1: `rust/scripts/grading-lti/http_diff_borderless_lti.sh` 15/15 identical
     (incl. 404 replay + refused anon/outsider/wrong-placement), `served="rust"`.
   - Gate 2: `external_tools_api_spec.rb[1:1:1]`, `[1:1:2]`, `:115`, `:124` (1/0 each),
     `discussion_index_menu_tools_spec.rb[1:1]` (1/0), `quizzes_index_menu_tools_spec.rb` (2/0),
     `assignments_index_menu_tools_spec.rb` (3/0), `wiki_direct_share_import_spec.rb` (4/0)
     — identical in external and rust modes.
   - Gate 3: `served="rust"` (note: `session_token` 302 sets `used_remember_me_token`,
     causing shared `page/shell.rs` `"session state"` fallback on the follow-up GET in API token specs).

3. `gradebooks#show with post_grades LTI tools` (**17 reqs**):
   `0894bc2c55c` (`gradebook: port post_grades LTI tools on gradebooks#show`).
   Ports `GradebooksController#post_grades_ltis` (LTI 1 + LTI 2 message handlers,
   sorted and capped at 11).
   - Gate 1: `rust/scripts/grading-lti/http_diff_post_grades.sh` 5/6 identical
     (`post_grades_ltis` 100% identical across teacher basic, >10 truncated to 11,
     admin, refused student/outsider/anon; 1 unrelated pre-existing admin
     `sis_import_id: null` diff in `sections`).
   - Gate 2: `gradebook_post_grades_enhanced_modal_spec.rb` 9/0 both (347s -> 76s);
     `gradebook_post_grades_to_sis_spec.rb` 20/8 both (all 8 failures identical).
   - Gate 3: `served="rust"` on LTI 1 tools (LTI 2 still hits shared `page/context.rs`
     `"LTI 2 apps or plugin settings"`).

4. `gradebooks#grade_summary rubrics` (**17 reqs**):
   `e539252476e` (`gradebook: port rubrics on gradebooks#grade_summary`).
   Renders visible rubric assessments, `ENV.rubrics`, unread dots, and React rubric
   containers matching `Submission#visible_rubric_assessments_for`.
   - Gate 1: `rust/scripts/grading-lti/http_diff_grade_summary_rubrics.sh` 6/6 identical
     (student `/grades`, student `/grades/:id`, teacher, observer, refused outsider/anon),
     `served="rust"`.
   - Gate 2: `rubrics_teacher_spec.rb` 19/0 both (256s -> 54s);
     `grades_spec.rb` 12/0 both (89s -> 77s).
   - Gate 3: `served="rust"` (uncovered pre-existing `anonymous comment author` fallback on
     some `grades_spec.rb` examples).

5. `gradebook_history_api` (`feed` 7 + `submissions` 2 + `day_details` 1 + `days` 1 = **11 reqs**):
   `5276c74c709` (`gradebook: port gradebook_history_api endpoints`).
   Ports all four endpoints with `AssignmentView` and versioned `submission_attempt_json`.
   - Gate 1: `rust/scripts/grading-lti/http_diff_gradebook_history.sh` 13/13 identical
     (all 4 endpoints, autograded `0`, filters, pagination, refused student/outsider/anon),
     13/13 `served="rust"`.
   - Gate 2: `gradebook_history_api_spec.rb` 10/0 both (303s -> 27s).
   - Gate 3: 11/11 `served="rust"`.

6. `originality_report version without submitted_at` (**6 reqs**):
   `f09d7c021a1` (`lti: parse submitted_at YAML on originality_report attempt`).
   Parses `submitted_at` from `Submission` version YAML (`Time`, `DateTime`,
   `ActiveSupport::TimeWithZone`, `Nil`) with full precision.
   - Gate 1: `rust/scripts/grading-lti/http_diff_originality_attempt.sh` 6/6 identical, `served="rust"`.
   - Gate 2: `originality_reports_api_spec.rb:957` (1/0 both), `:972` (1/0 both).
   - Gate 3: 4/4 POSTs `served="rust"`.

7. `rubric_assessment_json style=full with rubric_association` (2) +
   `unsupported alignment content_type` `"Rubric"` (4) = **6 reqs**:
   `1e16458243a` (`outcomes_rubrics: port style=full assoc and Rubric align`).
   - Gate 1: `rust/scripts/grading-lti/http_diff_rubric_alignment.sh` 7/7 identical
     (incl. refused outsider/anon), 7/7 `served="rust"`.
   - Gate 2: `rubrics_api_spec.rb:335` (1/0), `:783` (1/0),
     `outcome_results_api_spec.rb:916` (1/0), `:940` (1/0) — both modes identical.
   - Gate 3: 4/4 `served="rust"`.

8. `lti_registrations_next context controls` (**5 reqs**):
   `b2fdee8da07` (`lti: filter LTI 1.3 tools by context controls`).
   Ports `Lti::ContextControl.deployment_ids_for_context` path filtering across
   `external_tools` and `lti_apps`.
   - Gate 1: `rust/scripts/grading-lti/http_diff_lti_context_controls.sh` 7/7 identical
     (course/subaccount/root context controls + refused outsider/anon), 7/7 `served="rust"`.
   - Gate 2: `asset_processor_spec.rb` 3/1 both (1 failure identical).
   - Gate 3: 2/2 `launch_definitions` `served="rust"`.

9. `user_outcome_results admin account chain` (**3 reqs**):
   `2405efa86bd` (`outcomes: render admin account chain on outcome results`).
   - Gate 1: `rust/scripts/grading-lti/http_diff_user_outcome_results.sh` 6/6 identical
     (teacher, root admin, subaccount admin, refused student/outsider/anon), `served="rust"`.
   - Gate 2: `user_outcome_results_spec.rb` 3/0 both.
   - Gate 3: 3/3 `served="rust"`.

10. `points-based scheme data` (**3 reqs**):
    `604ab411ebd` (`grading_config: port points-based grading standard writes`).
    Encodes points-based `grading_scheme_entry` rows as Ruby `BigDecimal` YAML scaled by `scaling_factor`.
    - Gate 1: `rust/scripts/grading-lti/http_diff_points_scheme.sh` 5/5 identical
      (admin, teacher, invalid 400, refused student 403, anon 401), `served="rust"`.
    - Gate 2: `grading_standards_api_spec.rb:153` 1/0 both.
    - Gate 3: `served="rust"`.

11. `crosslist_check allowed=true` (**3 reqs**):
    `5efd1817f34` (`enrollments: port sections#crosslist_check allowed=true`).
    Serializes section, course, and account ActiveRecord JSON with AR defaults.
    - Gate 1: `rust/scripts/grading-lti/http_diff_crosslist_check.sh` 6/6 identical
      (admin by id/sis_id, blueprint, teacher, student; anon proxied 401), `served="rust"`.
    - Gate 2: `sections_api_spec.rb:945` (1/0 both), `cross_listing_spec.rb` (5/0 both).
    - Gate 3: 4/4 `crosslist/confirm` `served="rust"`.

12. `term enrollment date overrides` in `routes/pacing` (**2 reqs**; `routes/pacing` now has **0** fallbacks):
    `50826b6001d` (`pacing: port term enrollment date overrides in presenter`).
    - Gate 1: `rust/scripts/grading-lti/http_diff_pacing_term_override.sh` 5/5 identical
      (incl. `course_pacing/new` 200 with overridden `start_at` + refused student/outsider/anon),
      5/5 `served="rust"`.
    - Gate 2: `courses_api_spec.rb:2791` 2/0 both (hits shared `serializers/src/course.rs:770`,
      which shares the same fallback reason string).

## Not done (largest first, from cp9)
- Unregistered `POST /courses/:id/gradebook/update_submission` (39): blocked on slot 5
  (`submissions-writes`) landing `Assignment#grade_student`.
- Unregistered `/api/lti/tool_settings/:id.json` (`GET` 17, `PUT` 6).
- `gradebook_csvs#create runs GradebookExporter` (6), `GET/POST .../submissions_upload/:id` (4+2).
- `routes/enrollments`: `section date change with enrollments` (5), `crosslist with enrollments/assignments/associations` (5),
  `uncrosslist` (3+2), `pagination_override_key_list` (2), `temporary enrollment destroy` (2), plus 1s.
- `GET /courses/:id/external_tools/:id/resource_selection` (5).
- `gradebooks#show with exported CSV attachment` (4): started and reverted before commit
  (`ENV.attachment` and `ENV.gradebook_csv_progress` serialize raw AR JSON with integer IDs
  while `page/layout.rs` stringifies `ENV` IDs); draft scripts saved in `/scratch/wave10-leftovers/grading-lti/`.
- `routes/lti`: `logout_service Rails.cache callback store` (4), `lti_apps master course restrictions` (2),
  `external_tool` update/estimated_duration (2+2), `turnitin_outcomes_placement` (2), plus 1s and LTI OAuth/mock endpoints.
- `routes/outcomes_rubrics`: `rubric clone on read-only/cross-context update` (4),
  `CanvasSanitize` descriptions (3+3+1), `LiveAssessments` (2), `sis_user_id` (2), plus 1s.
- `routes/grading_config`: `grading period routing 404` (2).
- `routes/gradebook`: `gradebooks#show unauthorized HTML` (2), `non-hash entry in column_data` (1),
  `gradebooks#grade_summary discussion checkpoints` (1).

## Notes
- **Security fixes**:
  - `external_tool_show_html_action` (`c082a2cfc19`): added missing `cshell.can("read")` check
    on the course before rendering `external_tools#show` HTML.
  - `gradebooks#grade_summary` (`e539252476e`): matched Rails' `Submission` `:read_grade` policy
    so observers cannot view unposted non-grading rubric assessments (`sub.posted_at.is_none()`).
  - `sections#crosslist_check` (`5efd1817f34`): explicitly excludes `Course#uuid` to match
    `Course.serialization_excludes`.
- **Shared files**: only `22db12d9226` (`page/mod.rs`, `page/layout.rs`, `page/templates/borderless_lti.html`),
  backwards-compatible in its own commit. No new crate dependencies.
- **Diff size**: +4,255 / -274 lines across 12 commits (including Gate 1 scripts; ~+2,321 / -274 Rust lines).
  Built and tested from `/scratch/wt/w10-grading-lti` (removed at wrap-up along with `/scratch/cargo/w10-grading-lti`).
