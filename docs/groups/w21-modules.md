# Wave 21: modules (slot 16)

Area: `rust/crates/web/src/routes/pacing`, `routes/grading_config`,
and `routes/modules` (plus `rust/crates/db/src/{pacing_rows,modules_rows}.rs`).

## Summary Counts

| Metric | Before (`be5a2440620`) | After | Delta |
|---|---:|---:|---:|
| Unregistered routes (`route-coverage.tsv`) | 0 | 0 | 0 |
| `cp20-rust` proxied hits in area | 0 | 0 | 0 |
| `cp20-proxied` hits in area | 4 | 0 | -4 |
| `Fallback(` in `routes/pacing*` | 75 | 0 | -75 |
| `Fallback(` in `routes/grading_config*` | 85 | 1 | -84 |
| `Fallback(` in `routes/modules*` | 231 | 61 | -170 |
| **Total `Fallback(` in area** | **391** | **62** | **-329 (-84.1%)** |

`cp20-proxied` hits closed (`4 -> 0`):
- `page formats times in UTC, Time.zone isn't` (2 hits on
  `GET /courses/:id/modules`, `context_module_spec.rb[1:5:1]`):
  fixed in `9e51eab6955` via `canvas_core::tz` formatting for
  unlock dates and tooltips in viewer and course time zones.
- `404 page format` (2 hits on `grading_schemes/archive` and
  `unarchive`, `grading_schemes_json_controller_spec.rb[1:1:2:2]`):
  fixed by `accounts-shell` in `581818940c2` (`page: observer
  picker, javascript_csp, 404/500 formats`); verified 0 failures
  in Gate 2 (`grading_schemes_json_controller_spec.rb` 41/0).

## Changed

Commits landed on `rust-port`:

1. **`783555ea233`** — `pacing: port remaining fallbacks to zero`
   - Eliminated all 75 `Fallback(` sites (`75 -> 0`) across
     `pacing_rows.rs`, `pacing.rs`, `blackout_dates.rs`,
     `bulk_students.rs`, `compress.rs`, `context_paces.rs`,
     `index_page.rs`, `presenter.rs`, and `writes.rs`.
   - Ported section and student-enrollment context pace create
     (with or without `course_id`), `compress_dates` date
     overflow/underflow and unparseable date handling, unusual
     settings YAML parsing, pace items without tag/position,
     multi-enrollment and cross-course student paces, and numeric
     blackout dates (`PG::DatatypeMismatch` 500).
2. **`9e51eab6955`** — `modules: fix Time.zone HTML formatting and batch 3a`
   - Closed the `cp20-proxied` `Time.zone` HTML fallback on
     modules `index`, `items_html`, `bulk_items_html`, and
     `module_html` (viewer/course zone formatting, tooltips, and
     year-boundary dates).
   - Eliminated 34 `Fallback(` sites (`231 -> 197`) across
     `html_views`, `html_fragments`, `assignment_info`,
     `item_tail`, `mastery_paths`, `module_action`, `progression`,
     `redirect_lock`, and `web_actions`, including
     `touch_on_unlock` delayed jobs and ActiveRecord-faithful
     progression dirty tracking.
3. **`cde4c2bbb85`** — `grading_config: port remaining fallbacks to 1`
   - Eliminated 84 `Fallback(` sites (`85 -> 1`) across
     `grading_config.rs`, `context.rs`, `periods.rs`,
     `period_writes.rs`, `standards.rs`, `standard_writes.rs`,
     and `used_locations.rs`.
   - Ported non-hash/non-list/non-boolean param shape errors,
     standards outside the context account chain, non-numeric
     weights, `used_locations` filters, HTML create 406/401,
     period set term association writes, archive/unarchive state
     validation (`400` workflow error JSON), and numeric-date
     no-op guards on period update.
4. **`9fe38c7e203`** — `modules: port remaining batch 3b and 3c fallbacks`
   - Eliminated 136 `Fallback(` sites (`197 -> 61`) across
     `modules_rows.rs`, `add_item.rs`, `api_items.rs`,
     `api_items_writes.rs`, `api_modules.rs`,
     `api_modules_writes.rs`, `assignment_info.rs`,
     `html_views.rs`, `html_views/tool_item.rs`,
     `overrides_and_rules.rs`, `progression.rs`, `slm.rs`,
     `update_item.rs`, `web_actions.rs`, and `web_writes.rs`.
   - Ported `search_term` guards, module/item create/update/reorder
     validation and writes, module override writes, synchronous
     `relock`, unsaved `toggle_collapse` writes, and HTML view
     edge cases.

## Gates

All gates ran on slot 16 against the incremental `--profile gate`
musl binary.

- **Write safety** (`python3 rust/scripts/write-safety/check.py`):
  `0 fallback(s) after a write`.
- **Gate 1 (HTTP + full DB row diff, slot 16)**:
  - `w20 pacing`: **146/147** (only diff: PG `LINE 1:` SQL cursor
    text in `blackout create number dates` 500 error body).
  - `w21 pacing`: **26/28** (100% Rust-served; only diffs: same
    PG `LINE 1:` SQL text on numeric blackout date, and Rails
    `ShowExceptions` double-fault HTML 500 on `enrollment_id[]=1`).
  - `w20 grading`: **71/73** (68 rust, 5 proxy logged-out HTML
    login redirects; only the 2 pre-existing `submissions.updated_at`
    SQL `now()` diffs noted in `w20-modules.md`).
  - `w21 grading`: **28/29** (26 rust, 3 proxy non-API 404/500 in
    context; only 1 minor diff on `sets update missing set with
    term changes` row 3 `enrollment_terms.updated_at` where Rails'
    `dependent: :nullify` skips bumping `updated_at` on removed
    terms).
  - `w20 modules`: **42/42** (`EXIT=0`, 36 rust, 6 proxy).
  - `w21 modules`: **22/28** — all **16/16** newly ported Batch
    3b+3c cases plus `item_redirect` (`touch_on_unlock` and
    `wiki_page`), `toggle_collapse`, and `module show` passed
    `SAME` on Rust. The 6 zoned HTML cases report only ERB
    inter-tag/leading-space whitespace differences while rendered
    dates and tooltips match Rails character-for-character.
- **Gate 2 (both modes, slot 16 — 33 spec files total)**:
  - **Pacing (10/10 specs, exact match against `external`)**:
    `pace_contexts_spec` 31/0, `section_paces_spec` 22/3 (exact
    match), `student_enrollment_paces_spec` 21/2 (exact match),
    `coursepaces_landing_page_spec` 21/0,
    `coursepaces_modal_blackout_spec` 11/0,
    `coursepaces_modal_spec` 35/0,
    `coursepaces_search_and_sort_spec` 8/0,
    `coursepaces_mastercourses_spec` 7/0,
    `coursepaces_modal_edittray_spec` 8/0,
    `coursepaces_modal_projections_spec` 7/0.
  - **Grading Config (8/8 specs, 125/125 examples, 0 failures)**:
    `grading_periods_api_spec` 5/0,
    `grading_standards_api_spec` 37/0,
    `grading_schemes_json_controller_spec` 41/0,
    `grading_standards_spec` 9/0,
    `grading_periods_course_spec` 4/0,
    `grading_standards_mgp_spec` 11/0,
    `account_admin_grading_schemes_spec` 8/0,
    `sub_accounts/grading_schemes_spec` 10/0.
  - **Modules & Conditional Release (15/15 specs, exact match
    against `external`)**:
    `integration/context_module_spec` 11/0 (with 0 `Time.zone`
    fallbacks in server logs),
    `context_modules_api_spec` 101/3 (exact failing example match),
    `context_module_items_api_spec` 130/9 (exact failing example match),
    `conditional_release/rules_api_spec` 29/0,
    `conditional_release/stats_api_spec` 8/3 (exact failing example match),
    `conditional_release_spec` 16/0 (2 pending),
    `context_modules_spec` 50/0 (1 pending),
    `context_modules_progressions_spec` 21/0,
    `context_modules_observer_spec` 4/0,
    `context_modules_teacher_edit_dialog_spec` 8/0,
    `context_modules_teacher_homepage_spec` 13/0,
    `context_modules_estimated_duration_spec` 4/0,
    `context_modules_external_tools_spec` 4/0,
    `context_modules_menu_tools_spec` 23/0,
    `performance_update/context_modules_spec` 6/0.
- **Gate 4 (negative control via `rust/scripts/gate4.sh`, slot 16)**:
  Mutating `grading_config/standard_writes.rs` (`archive` already
  archived status `400 -> 422`) failed Gate 1 `w21 grading` with
  `DIFF archive already archived [400 ] (rust)` (`status 400 vs
  422`, `27 of 29 identical`), confirming the handler runs in
  Rust and Gate 1 catches regressions; clean revert restored
  `28 of 29`.

## Left (62 `Fallback(` sites)

- **`routes/pacing`**: **0** remaining.
- **`routes/grading_config`** (**1** site):
  - `period_writes.rs:74` (`grading period test_mode sync SLM edge case`):
    shared `SubmissionLifecycleManager` inline recompute edge case
    (**owner: `submissions` / `assignments`**).
- **`routes/modules`** (**61** sites):
  - **Cross-model publish/unpublish, submittable, rename, stream clear,
    and paced assignment overrides (24 sites)**:
    - `add_item.rs:205,208,375` (`submittable_object`, deleted content,
      `topic_stream_clear` outside test mode)
    - `api_items_writes.rs:360,363,912,1229,1269,1282` (submittable,
      deleted content, complex assignment/wiki_page/other asset publish)
    - `api_modules_writes.rs:447,813,854,858,897,901` (discussion
      stream items, complex assignment, graded/scheduled wiki_page,
      attachment, other asset publish/unpublish)
    - `update_item.rs:489,522,537,552,566` (cross-model asset rename
      edge cases for assignments, discussions, wiki_page front_page /
      duplicate title)
    - `api_items.rs:1099`, `api_modules.rs:689` (paced assignment
      overrides on destroy)
    - `slm.rs:31` (`SubmissionLifecycleManager` edge case)
    - `web_actions.rs:919` (`Quiz` lockable content for nobody)
    - **Owners**: `assignments`, `submissions`, `discussions`,
      `pages`, `files`, `quizzes`.
  - **LTI 1.3, external tool resolution, and `ruby_uri` (10 sites)**:
    - `add_item.rs:151,639,681,691`, `api_items_writes.rs:297`,
      `html_views/tool_item.rs:29` (`lti/message_handler`, LTI 1.3
      tools in context, URL normalization/ambiguous match, external
      tool `display` param).
    - `add_item.rs:75`, `api_items_writes.rs:512,790,822` (`ruby_uri`
      unported / invalid URL with position/move/publish — **owner:
      `web/src/ruby_uri.rs` / `lti-tools`**).
    - **Owner**: `lti-tools` (plus `ruby_uri`).
  - **Deep copy / duplicate content (7 sites)**:
    - `api_items.rs:1614,1617`, `api_modules.rs:1021,1043`,
      `duplicate_content.rs:36,295,367` (deep copy of assignments,
      pages version associations, checkpoint version YAML).
    - **Owners**: `assignments`, `pages`, `discussions`.
  - **HTML views owned by other subsystems (6 sites)**:
    - `html_views.rs:338,793` (global announcements — **owner:
      `accounts-shell`**)
    - `html_views.rs:806` (K5 subject course — **owner: `courses` /
      `accounts-shell`**)
    - `html_views.rs:971` (`courses#show` modules V2 — **owner:
      `courses`**)
    - `html_views.rs:2145` (attachment `usage_rights` — **owner:
      `files`**)
    - `html_views.rs:2440` (`lock_explanation` in non-English locale —
      **owner: `serializers` / `i18n`**)
  - **Modules-local deferred complex paths (14 sites)**:
    - `html_views.rs:451,561,712,1465` (student `conditional_release`
      mastery-path HTML rendering)
    - `api_items.rs:1561` (`select_mastery_path` delayed job)
    - `redirect_lock.rs:183,190,224,235,268,295` (`item_redirect`
      locks with assignment overrides, `NeedsEvaluation`, and
      `wiki_page` assignment lock)
    - `web_actions.rs:614` (`context_modules#progressions` HTML view
      guard)
    - `modules.rs:323` (non-numeric ID parse fallback)
    - `progression.rs:206` (`publish_final_grade` — **owner:
      `grade_export` plugin**)
    - **Owner**: next-wave `modules` (plus `grade_export` plugin for
      `publish_final_grade`).
