# w21 quizzes

Slot 11. Worktree based on `rust-port` `be5a2440620760740d68594e8191ee5924697518`, fast-forwarded cleanly between commits (`8789aaf4a75`, `24f718a333e`, `e5894b473c4`).

## Counts

- **Area `Fallback(` sites**: **348 -> 113** (**-235 net, -67.5%**), with 6 files reduced to 0:

| File | Before | After | Delta |
|---|---:|---:|---:|
| `rust/crates/web/src/routes/quizzes/answer_serializers.rs` | 4 | 0 | -4 |
| `rust/crates/web/src/routes/quizzes/classic_writes.rs` | 30 | 13 | -17 |
| `rust/crates/web/src/routes/quizzes/common.rs` | 13 | 7 | -6 |
| `rust/crates/web/src/routes/quizzes/edit_page.rs` | 11 | 6 | -5 |
| `rust/crates/web/src/routes/quizzes/extra_pages.rs` | 7 | 1 | -6 |
| `rust/crates/web/src/routes/quizzes/groups_questions_api.rs` | 6 | 0 | -6 |
| `rust/crates/web/src/routes/quizzes/history_page.rs` | 24 | 6 | -18 |
| `rust/crates/web/src/routes/quizzes/index_page.rs` | 6 | 3 | -3 |
| `rust/crates/web/src/routes/quizzes/module_action.rs` | 1 | 1 | +0 |
| `rust/crates/web/src/routes/quizzes/new_quizzes.rs` | 4 | 3 | -1 |
| `rust/crates/web/src/routes/quizzes/not_found.rs` | 1 | 0 | -1 |
| `rust/crates/web/src/routes/quizzes/overrides_api.rs` | 2 | 1 | -1 |
| `rust/crates/web/src/routes/quizzes/question_banks.rs` | 25 | 4 | -21 |
| `rust/crates/web/src/routes/quizzes/question_banks_api.rs` | 10 | 0 | -10 |
| `rust/crates/web/src/routes/quizzes/questions_crud.rs` | 26 | 12 | -14 |
| `rust/crates/web/src/routes/quizzes/quizzes_api.rs` | 24 | 6 | -18 |
| `rust/crates/web/src/routes/quizzes/score_updates.rs` | 17 | 8 | -9 |
| `rust/crates/web/src/routes/quizzes/show_page.rs` | 25 | 16 | -9 |
| `rust/crates/web/src/routes/quizzes/statistics.rs` | 14 | 1 | -13 |
| `rust/crates/web/src/routes/quizzes/stats_reports_api.rs` | 14 | 3 | -11 |
| `rust/crates/web/src/routes/quizzes/submissions_api.rs` | 21 | 0 | -21 |
| `rust/crates/web/src/routes/quizzes/submit.rs` | 21 | 13 | -8 |
| `rust/crates/web/src/routes/quizzes/tail_pages.rs` | 4 | 2 | -2 |
| `rust/crates/web/src/routes/quizzes/take_page.rs` | 33 | 7 | -26 |
| `rust/crates/web/src/routes/quizzes/web_mutations.rs` | 5 | 0 | -5 |
| **Total** | **348** | **113** | **-235** |

- **cp20 proxied hits owned by `quizzes`**: **1 -> 0**
  - `GET /courses/:id/quizzes/:id/history` (`quizzes#history completed ungraded submission`, `spec/integration/quizzes_spec.rb[1:3:1:4]`): fixed in Commit 1 (`581df5a1442`).
  - Remaining 2 hits on quiz routes are owned by other areas: `POST /api/v1/quiz_submissions/:id/questions` (`api_user_content HTML rewrite` `<select>` in `MultipleDropdowns`, owned by `discussions` / `user_content.rs`) and `GET /courses/:id/quizzes/:id` (`page without a login`, owned by `accounts-shell`).
- **Unregistered Rails routes in area (`rust_registered=no` in `rust/oracle/route-coverage.tsv`)**: **3 -> 0**
  - `GET /courses/:course_id/question_banks/:id/edit` (`question_banks#edit` -> `question_banks_action_not_found`)
  - `GET /accounts/:account_id/question_banks/:id/edit` (`question_banks#edit` -> `question_banks_action_not_found`)
  - `GET /api/v1/quiz_submissions/:quiz_submission_id/questions/:id` (`quizzes/quiz_submission_questions#show` -> `action_not_found_route`)
- **All 5 wave 20 quizzes items (`w20-quizzes.md`)**: **5 -> 0** (all closed).

## What changed (landed commits on `rust-port`)

1. **`581df5a1442`** (`rust: fix w20 quizzes parity, routes, and 74 fallbacks`) — 18 files, `Fallback(` 348 -> 274 (-74):
   - Full `_display_question`/`_display_answer` results renderer + `user_content` rewrite in `history_page.rs`, `show_page.rs`, `tail_pages.rs`.
   - `edit_page.rs` attribute/class whitespace, 4 ERB HTML comments, and raw-vs-shown `user_content` rewrite (`rewrite_question_display_html`).
   - `submissions_api.rs` & `submit.rs`: `question_answered` event + exact `Hash` (Symbol keys) / `HWIA` (String keys) YAML on `answer` and `flag`/`unflag`.
   - `quiz_submissions_by_ids` SQL `IN (...)` ordering + `submission_needs_grading_full` across `show`, `history`, `submissions_index`, `grade_by_ids` (eliminating `cp20-proxied` hit).
   - Registered all 3 unregistered routes (`question_banks/{id}/edit` course+account with `legacy_math: true` + `sentry_boot`, and `quiz_submissions/{id}/questions/{id}`).
   - Cleared fallbacks across `answer_serializers.rs` (4->0), `question_banks_api.rs` (10->0), `groups_questions_api.rs` (6->0), `web_mutations.rs` (5->0), `not_found.rs` (1->0), `overrides_api.rs`, `tail_pages.rs`.
2. **`47672ebc5f4`** (`quizzes: remove 103 fallbacks and fix question_banks#show`) — 13 files, `Fallback(` 274 -> 171 (-103):
   - Non-UTC timezone parsing (`time_parse::zone_parse`, `ar_cast`, `course_zone`, `time_with_zone_in`), `HorizonValidators::QuizzesValidator`, hash `hide_results`, `locked`, `scoring_policy`, `reorder` error shapes, and `$CANVAS_` link processing in `quizzes_api.rs`, `classic_writes.rs`, `index_page.rs`.
   - `take_page.rs` GET/POST eligibility (`ShowMode::Show`/`AccessCode`/`InvalidIp`, overdue grading, `ip_filter`, eliminating the last `w20-quizzes` proxy hit `take POST lockdown s`).
   - `stats_reports_api.rs` & `extra_pages.rs`: section-limited & differentiated scoping (`caller_limited_sections`, `filter_students_for_differentiated_quiz`), `moderate` `search_term`/`last_updated_at`.
   - `question_banks.rs` & `score_updates.rs`: `PARAMETER_MISSING`/alignments/title-length/cross-context `managed` & `move_questions`, `update_api` `"self"` & empty scores, `update_scores` RuntimeError/nil-version parity.
   - Fixed real bug caught by `question_banks_spec.rb`: `can_add` ("Add a Question" button) now checks `manage_assignments_add || manage_assignments_edit` matching `AssessmentQuestion` `:create` policy.
   - Fixed `question_banks#show` HTML parity unmasked by `488eb1a009e` (`active_tab: None`, relative `context_url` paths, `/outcomes/list`, `utf8` + conditional CSRF, calculated/comments blocks, `max_combinations`).
3. **`c07385b62a8`** (`quizzes: clear 58 fallbacks and deduplicate score stats`) — 10 files, `Fallback(` 171 -> 113 (-58):
   - `statistics.rs` (14->1): question groups `current_points_possible`, `matching` without matches, `fmt2`/`num_of`, `essay` missing points, `item_summary` edge cases.
   - `questions_crud.rs` (26->12): `missing_word_question`, `calculated_question`, `unknown` question types, `FieldTooLongError`, `extract_answers_list`, `existing_questions` `find_bank` 204/401, `update` generated question & non-hash errors.
   - `submissions_api.rs` (3->0): scientific-notation `formatted_answer`, `Fallback::AFTER_WRITE`.
   - `show_page.rs`, `history_page.rs`, `question_banks.rs`, `take_page.rs`, `common.rs`, `submit.rs`, `score_updates.rs`: shared `ctx.utc_only(&shell)?`, `load_observer_context`, concluded-course `restrict_quiz_questions`, `history` `version` param (`ruby_to_i` + 404), `question_banks#index` `include_bookmarked`/`inherited` & deleted bank show, timed submission completion in `submit.rs`, and removed duplicate `score_statistics::update` in `submit.rs` now handled by `submissions_grading.rs`.

## Gates

- **Write-safety**: `python3 rust/scripts/write-safety/check.py rust/crates/web/src/routes/quizzes/ rust/crates/web/src/routes/quizzes.rs` -> `0 fallback(s) after a write` on all 3 commits.
- **Table tests**: `cargo test -p canvas-web --lib table_tests` -> `1 passed; 0 failed` on all 3 commits.
- **Gate 1 (`rust/scripts/w20-quizzes/run.sh all seed.rb`, HTTP + full DB row diff on slot 11)**:
  - Baseline: 102 / 114 identical (4 proxied).
  - Commit 1 (`581df5a1442`): **114 / 114 identical**.
  - Commit 2 (`47672ebc5f4`): **114 / 114 identical** and **114 / 114 served by `(rust)`** (0 proxied).
  - Commit 3 (`c07385b62a8`): **114 / 114 identical** and **114 / 114 served by `(rust)`** (0 proxied).
- **Gate 2 (`both-modes.sh --only "external rust"` on slot 11)**: **19 spec files (all 15 quiz API specs + all 4 quiz integration specs), 398 examples, 0 Rust-only failures**:
  - API (15): `course_quiz_extensions_api_spec.rb` (4/0), `outstanding_quiz_submissions_spec.rb` (6/0), `quiz_assignment_overrides_spec.rb` (6/0), `quiz_extensions_api_spec.rb` (4/0), `quiz_groups_api_spec.rb` (21/0), `quiz_ip_filters_api_spec.rb` (8/0), `quiz_questions_api_spec.rb` (18/1 == external 18/1), `quiz_reports_api_spec.rb` (23/0), `quiz_statistics_api_spec.rb` (6/1 == external 6/1), `quiz_submission_events_api_spec.rb` (12/0), `quiz_submission_files_spec.rb` (10/2 == external 10/2), `quiz_submission_questions_api_spec.rb` (35/2 == external 35/2), `quiz_submission_users_spec.rb` (8/0), `quiz_submissions_api_spec.rb` (48/2 == external 48/2), `quizzes_api_spec.rb` (114/4 <= external 114/5).
  - Integration (4): `question_banks_spec.rb` (4/0), `quizzes_spec.rb` (15/3 == external 15/3), `quiz_submissions_spec.rb` (6/3 == external 6/3), `quiz_regrading_spec.rb` (2/0).
- **Gate 4 (`rust/scripts/gate4.sh` negative control)**: mutated `question_banks.rs` (`active_tab: None` -> `Some("question_banks".into())`), rebuilt mutant incrementally, reverted cleanly; `w20-quizzes/run.sh banks seed.rb` caught `DIFF web show own [200 ] (rust)` (`60 of 61 identical`, `"active_context_tab":null` vs `"active_context_tab":"question_banks"`).

## Left (113 `Fallback(` sites, by owner)

- **`modules` (10)**: `module_action.rs` (`quiz module item with module locks`, 1), `common.rs` (`quiz/new quiz module overrides visibility` 2, `dates_hash_visible_to with module overrides` 1, `quiz locked_for module check` 1), `overrides_api.rs` (`new quiz module overrides visibility`, 1), `show_page.rs` (`module overrides` 2, `admin noop/module override dates` 1, `conditional_release rule` 1), `stats_reports_api.rs` (`quiz_submission_users module overrides`, 1) — note 1 overlaps `assignments` (`conditional_release`).
- **`lti-tools` (8)**: `new_quizzes.rs` (3 signed LTI launch/banks), `show_page.rs` (`ams_integration_enabled` 2, `quiz_menu_tools` 1), `index_page.rs` (`ams_integration_enabled` 1), `submit.rs` (`lockdown browser popup` 1).
- **`accounts-shell` (5)**: `show_page.rs` (`page without a login` 2, `persist_headless` 1), `take_page.rs` (`POST page with session state` 1, `special query param` 1).
- **`submissions` / `grading` (8)**: `score_updates.rs` (`GradeError::Fallback` 2, `outcome alignments` 1), `submit.rs` (`GradeError::Fallback` 2, `outcome alignments` 2), `common.rs` (`locked_for` pass-through 1).
- **`rubrics` / `outcomes` (3)**: `show_page.rs` (`enhanced_rubrics` 1), `questions_crud.rs` (`existing_questions bank alignments` 1), `question_banks.rs` (`complex mastery score` 1).
- **`assignments` / `calendar-notify` (15)**: `classic_writes.rs` (`grading periods` 2, `assignment_overrides` / `all_dates` / `suppress_assignment` 4, `notify_of_update` / `due date change with notifications` 2, `graded type transition` 1), `quizzes_api.rs` (`graded transition` 1, `destroy` module item / linked assignment cascades 4), `index_page.rs` (`destroy` linked assignment cascade 2), `edit_page.rs` (`grading periods` 1, `suppress_assignments` 1, `non-standard override` 1).
- **`files` / `user_content` (11)**: `tail_pages.rs` (`zip download` 1), `stats_reports_api.rs` (`quiz_report abort` CSV attachment 2), `submit.rs` (`answer links files` 1), `questions_crud.rs` (`html link processing` 3, `translate_links` 4).
- **`quizzes` remaining in-area edge cases (53)**:
  - Regrade & multi-attempt/preview flows: `submit.rs` (`anonymous`, `generate_submission`, `preview/settings_only`, `regrade` x2, `already graded` x2 = 7), `score_updates.rs` (`logged-out submission` x2, `not assigned to student`, `older attempt`, `submission data` = 5), `show_page.rs` (`preview` x2, `submission_versions preview`, `admin adhoc overrides limited visibility`, `regraded without attempt versions` = 5), `tail_pages.rs` (`submission_html preview` = 1), `questions_crud.rs` (`build_assignment`, `regrade_option` x2 = 3), `quizzes_api.rs` (`publish with questions` = 1), `classic_writes.rs` (`bulk publish/unpublish with submissions`, `update with student submissions`, `test_mode sync SLM edge case` = 3), `edit_page.rs` (`query override params`, `has student submissions` regrades, `calculated question values` = 3).
  - Complex question types & question-bank dynamic generation: `take_page.rs` (`generate_submission` missing/invalid `quiz_data`, question bank group, dynamic question type, complex question type = 5), `history_page.rs` (`ungraded submission_data`, `complex question type`, `changed_significantly_since`, `logged out submission`, `blank input html` x2 = 6), `statistics.rs` (`legacy question stats` = 1), `question_banks.rs` (`filtered html` `managed=1` x2, `fixup_quiz_math_questions` = 3), `extra_pages.rs` (`moderate paginated html` = 1), `common.rs` (`group override visibility` / `dates_hash_visible_to` group/noop = 2).

## Cost

- Start: `2026-12-10T00:37:02Z`
- End: `2026-12-11T04:40:00Z`
- Commits landed on `rust-port`: `581df5a1442`, `47672ebc5f4`, `c07385b62a8` (+ this report)
- Cleanup: stopped slot 11 containers (`canvas-test-server-11`, `canvas-rust-test-server-11`, `canvas-selenium-11`, `canvas-rce-api-11`), deleted `/scratch/cargo/w21-quizzes` and `/scratch/wt/w21-quizzes`.
