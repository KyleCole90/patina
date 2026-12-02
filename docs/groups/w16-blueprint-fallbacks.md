# Wave 16: blueprint-fallbacks (slot 4)

Ported Canvas's `MasterCourses` (Blueprint course) restriction, locking, downstream-change tracking, and template lifecycle logic once in shared Rust modules (`canvas-db::master_courses` and `canvas-web::master_courses`), then removed all 87 blueprint/master_course `Fallback(` sites present at base `e2cf0c72cda` across Areas A–I (plus 1 bonus `date_details.rs` site). Zero of those 87 sites remain at `rust-port` HEAD.

Gate scripts: `rust/scripts/blueprint-fallbacks/` (`http_diff.sh`, `http_diff.py`, `gate2.sh`, plus per-area `seed_<area>.rb` and `cases_<area>.py`).

## Shared Layer

- `rust/crates/db/src/master_courses.rs`: `RestrictedModel`, `EditType`, `Restrictions`, `BlueprintStatus`, YAML restriction parsing/encoding (`:content`, `:points`, `:due_dates`, `:availability_dates`, `:settings`, `:state`, `:all`), per-model column restriction tables (`Assignment`, `AssignmentGroup`, `Attachment`, `ContextModule`, `ContentTag`, `CoursePace`, `DiscussionTopic`, `LearningOutcome`, `Quiz`, `QuizGroup`, `QuizQuestion`, `AssessmentQuestionBank`, `AssessmentQuestion`, `WikiPage`), `master_content_tag` / `child_content_tag` lookups, `downstream_changes` merging and encoding, collection parent tracking, `sync_default_restrictions`, `destroy_subscriptions_for_template`, `why_cant_i_enable_master_course`, and `clear_syllabus_master_template_id`.
- `rust/crates/web/src/master_courses.rs`: `check_child_write_restrictions`, `is_editing_restricted`, `mark_downstream_if_child`, `mark_collection_downstream_if_child`, `master_course_api_restriction_data`, `load_api_restriction_data`, and `locked_error_reporter_json` (matching Canvas's global `Api::Errors::Reporter.to_json` format).

## Commits

- `4f3ec1c5201` — `master_courses: shared restriction and locking helpers`
- `61883c00390` — Area A (`files`, `media_objects`, `media_tracks`, 9 sites)
- `3bc2816bad6` — `master_courses: fix syllabus unlink and error JSON`
- `7e8a22ccb7d` — Area C (`discussions`, 3 sites)
- `1003c44755f` — `master_courses: add load_api_restriction_data helper`
- `0da4dcc92cc` — Area B (`pages`, 3 sites)
- `d01753a1e22` — `master_courses: store NULL when unlinking leaves empty YAML`
- `a7423938136` — Area D (`assignments`, 10 sites)
- `0e00b47b4c3` — Area E (`modules`, 8 sites)
- `4ed28ce2ae5` — Area F (`courses`, 16 sites)
- `36f2987c457` — Area G (`pacing`, 9 sites)
- `2445e3ce355` — Area H (`quizzes`, `question_banks`, `dashboard`, 23 sites)
- `cf5e0ef1ba7` — Area I (`graphql`, `migrations/master_courses`, 7 sites)
- `d6a8ee88dd5` — `scripts: fix Gate 3 path regex in blueprint gate2.sh`

## Sites Removed (87 of 87 blueprint/master_course sites + 1 bonus date_details site)

| Area | Commit | Count | Files & Removed Fallback Sites |
|------|--------|-------|--------------------------------|
| A: Files & Media | `61883c00390` | 9 | `routes/files.rs` (6: folder lock, folders_and_files ×2, folder destroy, file destroy, file_preview), `routes/files/media_objects.rs` (1: child attachment restrictions), `routes/files/media_tracks.rs` (2: destroy/update child) |
| B: Pages | `0da4dcc92cc` | 3 | `routes/pages/api_handlers.rs` (3: update restrictions, destroy, revert) |
| C: Discussions | `7e8a22ccb7d` | 3 | `routes/discussions/topics.rs` (3: create/update/destroy blueprint child) |
| D: Assignments | `a7423938136` | 9 (+1) | `routes/assignments/api_crud.rs` (2: update/destroy child), `blueprint.rs` (1: meta row), `checkpoint_dates.rs` (1: assignment blueprint), `date_details.rs` (3+1: assignment/page/discussion blueprint + page mastery paths noop), `groups_api.rs` (2: update restricted, reorder_assignments), `web_actions.rs` (child helper) |
| E: Modules | `0e00b47b4c3` | 8 | `routes/modules/api_items_writes.rs` (1), `api_modules_writes.rs` (1), `assignment_info.rs` (4: restrictions YAML/key/value/hash), `update_item.rs` (1), `web_writes.rs` (1) |
| F: Courses | `4ed28ce2ae5` | 16 | `routes/courses/home_html.rs` (1: wiki master course), `routes/courses/writes.rs` (15: syllabus_body restrictions, offer blueprint ×2, blueprint enable/disable/eligibility/unauthorized/destroy subscriptions, restrictions shape/key/type/stored/unauthorized/sync_default_restrictions) |
| G: Pacing | `36f2987c457` | 9 | `routes/pacing/index_page.rs` (7: template/restrictions YAML & by_type parsing), `routes/pacing/writes.rs` (2: child pace update & destroy) |
| H: Quizzes & Dashboard | `2445e3ce355` | 23 | `routes/dashboard/activity.rs` (1: todo quiz), `routes/quizzes/take_page.rs` (1), `index_page.rs` (3), `overrides_api.rs` (1), `quizzes_api.rs` (3), `classic_writes.rs` (3), `groups_questions_api.rs` (3), `questions_crud.rs` (2), `question_banks.rs` (6) |
| I: GraphQL & Migrations | `cf5e0ef1ba7` | 7 | `routes/graphql/ops_extra.rs` (1: GetModuleItemsQuery), `routes/graphql/ops_w12_outcomes.rs` (1: DeleteOutcomeLinks), `routes/migrations/master_courses.rs` (5: enqueue error label + 4 missing master_migration guards) |

## Sites Left

Zero of the 87 sites matching `Fallback("[^"]*(master|blueprint)` (excluding `mastery`) from base `e2cf0c72cda` remain in `rust/crates/`.

Two nearby non-regex blueprint sites remain intentionally:

1. `rust/crates/web/src/routes/migrations/master_courses.rs:987` (`cross-root-account child subscription`) — rejected before any write; cross-root-account child subscription validation requires cross-shard/cross-root account trust checks not yet ported.
2. `rust/crates/web/src/routes/quizzes/edit_page.rs:223` (`quizzes#edit locked content without description`) — read-only page fallback preserving Rails' exact 500 `nil.html_safe` behavior when a locked child quiz has a `NULL` description.

Three new blueprint fallback sites were added concurrently on `rust-port` by sibling Wave 16 route-porting workers after base `e2cf0c72cda` (in files that did not exist at base):

1. `rust/crates/web/src/routes/assignments/unregistered.rs:441` (`assignments_api#duplicate blueprint retry`, added by `fd5a378ce61`).
2. `rust/crates/web/src/routes/discussions/w16_b2.rs:273` (`discussion_topics#destroy blueprint child`, added by `51a5ec8543c`).
3. `rust/crates/web/src/routes/files/w16_b2_more.rs:238` (`files#destroy blueprint child`, added by `7e844003f6f`).

## Gates

- **Unit tests**: `canvas-db --lib master_courses` 7/7 passed; `canvas-web --lib -- master_courses table_tests` 3/3 passed.
- **Gate 1 (HTTP + DB diff + `served_by_rust`)**:
  - Area A (`files`): 35/35 identical, 35/35 `served_by_rust`, 0 DB diffs.
  - Area B (`pages`): 17/17 byte-identical, 17/17 `served_by_rust`, 0 DB diffs.
  - Area C (`discussions`): 16/16 semantically identical (15 byte + 1 key order), 16/16 `served_by_rust`, 0 DB diffs.
  - Area D (`assignments`): 26/26 status+body identical, 26/26 `served_by_rust`, 0 DB diffs.
  - Area E (`modules`): 15/15 semantically identical (13 byte + 2 key order), 15/15 `served_by_rust`, 0 DB diffs.
  - Area F (`courses`): 20/21 identical (only pre-existing 401 HTML shell ENV diff on `outsider_session GET /courses/1`), 20/21 `served_by_rust` (1 anon HTML fallback), 0 DB diffs.
  - Area G (`pacing`): 11/11 identical, 9/9 blueprint requests `served_by_rust` (2 unauth HTML auth fallbacks), 0 DB diffs.
  - Area H (`quizzes`): 33/33 status+body identical (28 byte + 4 key order + 1 pre-existing DELETE cache-control header), 33/33 `served_by_rust`, 0 DB diffs.
  - Area I (`graphql_mc`): 11/11 byte-identical, 10/10 non-anon `served_by_rust` (1 anon graphql login-redirect fallback), 0 DB diffs.
- **Gate 2 & Gate 3 (check-suite specs in `rust` vs `external` mode + Rust server log served counts)**:
  - Area A: `blueprint_files_spec.rb` 8/8 (40s vs 40s), `media_objects_controller_api_spec.rb` 2/2 (6s vs 6s), `files_controller_api_spec.rb` 144/144 (65s vs 68s), `folders_controller_api_spec.rb` 132/132 (62s vs 68s); Gate 3: 213 `served="rust"`, 0 `served="proxy"`.
  - Area B: `blueprint_pages_spec.rb` 1/1 (36s vs 10s), `child_course_pages_spec.rb` 4/4 (12s vs 13s), `master_course_pages_spec.rb` 2/2 (8s vs 8s), `wiki_pages_api_spec.rb` 55/55 (30s vs 37s); Gate 3: 61 `served="rust"`, 0 `served="proxy"`.
  - Area C: `blueprint_discussions_spec.rb` 1/1 (31s vs 14s), `discussion_topics_api_spec.rb` 245/245 (180s vs 193s); Gate 3: 339 `served="rust"`, 0 `served="proxy"`.
  - Area D: `blueprint_assignments_spec.rb` 14/14 (63s vs 56s), `assignment_groups_api_spec.rb` 53/53 (35s vs 34s); Gate 3: 81 `served="rust"`, 0 `served="proxy"`.
  - Area E: `blueprint_modules_spec.rb` 5/5 (25s vs 27s), `context_modules_v2/teachers/blueprint_modules_spec.rb` 4/4 (23s vs 25s), `context_modules_api_spec.rb` 98/98 (102s vs 82s), `context_module_items_api_spec.rb` 121/121 (113s vs 138s); Gate 3: 254 `served="rust"`, 0 `served="proxy"`.
  - Area F: `blueprint_lock_spec.rb` 9/9 (31s vs 38s), `blueprint_course_settings_spec.rb` 6/6 (25s vs 22s), `blueprint_setting_spec.rb` 7/7 across 2 runs (pre-existing `fixDialogButtons` JS timing flake on `/courses/:id/settings`), `courses_api_spec.rb` 427/427 (390s vs 349s); Gate 3: 74 + 63 + 408 = 545 `served="rust"`, 0 `served="proxy"`.
  - Area G: `coursepaces_mastercourses_spec.rb` 7/7 (25s vs 29s); Gate 3: 14 `served="rust"`, 0 `served="proxy"`.
  - Area H: `blueprint_quizzes_spec.rb` 10/10 (22s vs 23s), `quizzes_question_banks_spec.rb` 13/13 (39s vs 46s), `quizzes_api_spec.rb` 109/109 (51s vs 63s), `quiz_groups_api_spec.rb` 21/21 (12s vs 15s), `quiz_questions_api_spec.rb` 17/17 (13s vs 16s), `quizzes_api_controller_spec.rb` 7/7 (13s vs 18s); Gate 3: 272 `served="rust"`, 0 `served="proxy"`.
  - Area I: `master_templates_api_spec.rb` 45/45 (34s vs 40s), `blueprint_teacher_history_spec.rb` 1/1 (10s vs 11s), `blueprint_courses_sync_history_spec.rb` 4/4 (20s vs 22s); Gate 3: 78 `served="rust"`, 0 `served="proxy"`.
- **Gate 4 (negative control)**: Built `canvas-server-slot4-neg` in its own cargo target dir (`/scratch/cargo/blueprint-negctrl`) with `is_editing_restricted` disabled in `pages/api_handlers.rs::destroy`. Running Gate 1 (`GROUP=pages`) immediately caught both HTTP status diffs (`DELETE /api/v1/courses/2/pages/locked-page` and `content-locked-page`: 403 vs 200) and 3 DB diffs (`wiki_pages`, `versions`, `master_courses_child_content_tags`) — `15 of 17 identical; served_by_rust: 17 of 17; db_diffs: 3`.

| Cost | |
|---|---|
| Wall clock | 2026-12-02 02:32 to 05:42 UTC (~3h 10m) |
| Rust lines | +4012 / -473 across 38 crate files (incl. `canvas-db::master_courses` + `canvas-web::master_courses`); no new dependencies |
| Gate scripts | 21 files under `rust/scripts/blueprint-fallbacks/` |
