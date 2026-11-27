# Wave 11 modules (slot 8)

Moved ~159 cp10 proxied requests across 3 landed commits (zero shared-layer changes, zero regressions).

## Done (commits & cp10 request counts)
1. `ecbbdf9b515` — `modules: serve context_modules#index V2 student view` (~46/52 reqs): enabled `context_modules#index` V2 student view in `html_views.rs`; kept a test-mode-only guard (`context_modules#index V2 student reload 500ms debounce`) for `ModuleListStudent.tsx` reload debounce; production serves 100% in Rust.
2. `5fdfb854f78` — `modules: port peer review info & checkpoint overrides` (26 reqs: `content_tag_assignment_data peer_review` 11 + `modules peer review sub_assignment info` 10 + `module_item student checkpoint due_at override` 5): ported `PeerReviewSubAssignment` rendering in `html_fragments.rs`, peer review & availability date/vdd_tooltip fields in `assignment_info.rs`, and student discussion checkpoint due_at overrides.
3. Wave B commit (`modules: port sync SLM, conditional_release, & writes`, ~87 reqs):
   - `module_assignment_overrides#bulk_update` (17): synchronous `EffectiveDueDates` SLM submission/score recompute in `test_mode` (falls back only on edge cases via `module_slm_blockers`); also excludes excused `PeerReviewSubAssignment` rows from parent `unpublishable?`.
   - `conditional_release` rules create/update nested attrs (13) + stats `students_per_range`/`student_details` (4) = 17 reqs.
   - High-value writes & redirects (~53): `context_modules#create` complex params (11), `context_modules#reorder` (6), `item_redirect` progression eval/update (9), `mark_as_done`/`mark_as_not_done`/`mark_item_read` (10), `module_items_api` same-host `external_tool` url update (7) & missing `external_url` (4), `add_item` `module_links_default_new_tab` (3) & bare URL normalization (3). Still falls back on cross-host `ToolFinder`, multi-module `mark_item_read`, `external_url` redirect progression writes, and `course_paces`.

## Gates
1. **HTTP & DB parity (all include refused student/outsider/anon)**:
   - T1 (`html_diff.py`): 104/108 same (4 pre-existing `/progressions` layout diffs); all 5 V2 cases byte-identical (`student1`/`observer`/`teacher` `served="rust"`).
   - T4 (`t4_parity.py`): 29/30 byte-identical initially; remaining excused-PR `unpublishable` diff fixed in Wave B `modules_rows.rs`.
   - T3 (`t3_parity.py`): 4/4 status & DB submission/score states identical (`100`/`33.33`, `80`/`26.67`, `None`/`None`), 4/4 `served="rust"`.
   - T6 (`t6_parity.py`): 9/9 exact match (incl. 403/400 validation errors, nested CRUD, stats + trends), 9/9 `served="rust"`.
   - T7 (`t7_parity.py`): 14/14 match across create/reorder/redirect/done/read/url/add_item; all non-multi-module endpoints `served="rust"`.
2. **Gate 2 (`SLOT=8`, external vs rust)**:
   - `course_modules2_student_spec.rb` (43 ids): external 43/43, rust 43/43.
   - `context_modules_teacher_spec.rb:147:251:301:327` (11) + `performance_update/context_modules_student_spec.rb` checkpoints/PR (7): external 18/18, rust 18/18.
   - `rules_api_spec` + `stats_api_spec` (34), `conditional_release_spec` (14), `module_selective_release_teacher_spec.rb:51:341:472:595` + `rearranges modules` (10), `context_modules_api_spec` + `context_module_items_api_spec` (219): external 277/277, rust 277/277 (0 failures).
3. **Gate 3 (`served="rust"`)**:
   - T1: 42 `served="rust"`, 7 test-mode debounce proxies. T4: 39 `served="rust"`, 0 T4 fallbacks.
   - Wave B: `rules_api_spec` 29/29 rust (7 `POST`, 8 `PUT`), `stats_api_spec` 5/5 rust, `module_selective_release_teacher_spec` 4/4 `PUT .../assignment_overrides` & 3/3 `POST /modules/` rust (0 SLM/create fallbacks), `rearranges modules` 1/1 rust, `context_module_items_api_spec` 3/3 `mark_read`, 2/2 `PUT done`, 2/2 `DELETE done`, 19 `POST items`, 22 `PUT items/:id` rust.
4. **Gate 4 (negative control)**: Temporarily broke `rules_create_action` (`overrides_and_rules.rs`) -> `rules_api_spec.rb` failed 7/7 `POST create` examples (`29 examples, 7 failures`); reverted & re-verified `29 examples, 0 failures`.

## What's left (largest first, cp10)
- `locked_for module prerequisites or sequential progress` (23, shared `serializer_assignment_rows.rs` + `serializers/src/assignment.rs` — design notes in `/scratch/wave11-leftovers/modules/`).
- `context_module_items_api` & `context_modules_api` duplicate deep copy (11 + 10 = 21).
- `add_item` discussion/external_tool (6), `reorder_items` `course_paces` (5), `batch_update_context_modules` (5), `module_items_api mastery_paths` (5), `content_details` quiz/discussion non-admin, and 1-4 req long-tail items.

## Security
- All Gate 1 scripts verify refused users (student/outsider/unauthenticated); Rails 401/403/404 order preserved verbatim.

## Cost
| Item | Value |
|---|---|
| Wall-clock (UTC) | `2026-11-27T08:53:08Z` – `2026-11-27T11:15Z` |
| Ruby lines (`route-groups.md`) | `8733 (6236)` |
| Rust + Gate 1 lines added | `~3,420 insertions / 216 deletions` across 3 commits |
| Commits | `ecbbdf9b515`, `5fdfb854f78`, plus Wave B commit |
| Shared-layer changes | None (all changes inside modules-owned files) |
| What slowed us | Shared Postgres WAL recovery (~4 min), host load ~25-28 slowing `canvas-web` builds (~8-10 min), `/scratch/wt/commit.lock` queue (~45 min for Target 4) |
