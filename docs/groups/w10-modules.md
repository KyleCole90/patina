# Wave 10 modules (slot 8)

Moved ~238 cp9 proxied requests (235 fallbacks + 3 unregistered routes) across 5 landed commits, with zero leftovers.

## Done (commits & cp9 request counts)
1. `6aeea955c2d` — `modules: port context_modules#update_item` (60 reqs): web `POST /courses/:id/modules/items/:id` (title/indent/new_tab/external_url/completion_requirement/workflow_state, asset renames with wiki page slug/version, Horizon `estimated_duration`). Still falls back on quiz/discussion/external_tool renames, course_paces, SLM active overrides, non-English, and HTML unauthorized responses.
2. `c7e5b826ea0` — `serializers: quiz/discussion DA and content_details` (25 reqs; shared layer, backwards-compatible): added `visible_quiz_ids`/`visible_discussion_ids` to `ModuleRows`, removed `DA filter for quiz/discussion module item` fallback, and added `content_details` for admin `Quizzes::Quiz` (with `LockInfo`, including `missing_permission: "participate_as_student"`) and graded `DiscussionTopic`.
3. `56db2e48762` — `modules: port context_modules_api create and update` (30 reqs: 25 update + 5 create complex): full API `POST`/`PUT /api/v1/courses/:id/modules[/:id]` (attributes, position, prerequisites, publish/unpublish with warning items, `relock_warning`, progressions, Horizon checks). Still falls back on `course_paces`, selective release overrides, or blueprint master/child sync side effects.
4. `d4c00e5b2c2` — `modules: port item_sequence CYOE, add_item, progressions` (56 reqs: 20 `item_sequence mastery_paths`, 19 `progressions HTML`, 11 `add_item quiz`, 6 `add_item launch dimensions` + DA filter cleanup): only fall back on `mastery_paths` when sequence items have active `conditional_release_rules`; remove quiz/non-tool-iframe fallbacks in `add_item`; wire `GET /courses/:id/modules/progressions` HTML view (`student_view_button: None`); route `html_views`/`html_fragments` DA filtering through `progression::filter_tags_for_da` and fix CYOE-locked assignment-backed `WikiPage` DA visibility (`vis_asgs`).
5. `06610cf788a` — `modules: port module_items_api create, update, POST done` (67 reqs: 33 update + 31 create + 3 unregistered `POST .../done`): full API `POST /items`, `PUT /items/:id`, and `POST /items/:id/done` (`_method=put`/`delete`). Still falls back on `mastery_paths`, `course_paces`, SLM active overrides, discussion stream items, external tool LTI creation, and `mark_as_done`/`mark_as_not_done` writes.

## Gates
1. **HTTP parity (all include refused users)**:
   - `update_item_diff.sh`: 22/22 responses identical, 6/6 DB tables identical, 20/20 non-fallback `served="rust"`.
   - `add_item_diff.py`: 17/17 identical (incl. quiz `content_details`/`LockInfo`), `content_tags` identical, 16/16 non-HTML-refusal `served="rust"`.
   - `item_sequence_cyoe_diff.sh`: 18/18 identical, 16/18 `served="rust"` (2 active-rule fallbacks; outsider 403 `served="rust"`).
   - `html_diff.py`: 99/103 byte-identical; 4 `/progressions` pages differ only on shared `page/layout.rs` boilerplate (`CANVAS_COOKIE_CONSENT_STATE` + empty `Object.assign(ENV, {})`), zero semantic/ENV diff.
   - `api_items_write_diff.sh`: 30/30 responses identical, DB tables identical, 28/30 `served="rust"` (2 `mark_as_done` fallbacks; outsider 403 `served="rust"`).
   - `api_modules_write_diff.sh`: 17/17 responses identical, 3/3 DB tables identical, 17/17 `served="rust"`.
2. **Gate 2 (`SLOT=8`, `external` vs `rust`)**:
   - `update_item` Selenium (4 specs, 66 ids): external 66/66, rust 66/66 (0 failures).
   - API specs (`context_module_items_api_spec.rb` 121 + `context_modules_api_spec.rb` 98 = 219): external 219/219, rust 218/219 initially; the 1 failure (`:2106` CYOE-locked wiki page) fixed in `progression.rs` and re-verified passing (`51/51`).
   - Quick-wins Selenium (`context_modules_progressions`, `course_modules2_add_module_items`, `da_modules` = 50 ids) + `:2106`: external 50/50, rust 51/51 (0 failures).
3. **Gate 3 (`served="rust"`)**:
   - `update_item` run: ALL 868/878 (98.9%), MODULES 221/230 (96.1%), 0 `update_item` fallbacks.
   - API run: 196/261 (75.1%) — 19 `PUT .../items/:id`, 15 `POST .../items`, 28 `GET .../module_item_sequence`, 18 `PUT .../modules/:id`, 7 `POST .../modules` `served="rust"`, 0 DA / `content_details` fallbacks.
   - Selenium + CYOE run: ALL 668/706 (94.6%), MODULES 178/184 (96.7%) — 34 `GET .../progressions`, 20 `GET /api/v1/.../modules`, 16 `GET .../module_item_sequence`, 13 `POST .../items` `served="rust"`.

## What's left (largest first, cp9)
- `context_modules#index V2 student view` (52): frontend `ModuleListStudent.tsx` / GraphQL student view (investigate 500ms debounce / progression refresh timing).
- `locked_for module prerequisites or sequential progress` (23), `module_assignment_overrides bulk_update test_mode sync SLM` (17).
- `context_modules#create complex params` (11), `context_module_items_api duplicate deep copy` (11), `content_tag_assignment_data peer_review` (11), `context_modules_api duplicate deep copy` (10), `modules peer review sub_assignment info` (10).
- `conditional_release rules` create/update nested attributes (7 + 6), `context_modules#reorder web write` (6), `add_item` discussion/url/new_tab/external_tool (5+3+3+1), `item_redirect` progression eval/update (5+4+2), `reorder_items` with `course_paces` (5), `batch_update_context_modules` (5), `module_items_api mastery_paths` (5), `student checkpoint due_at override` (4), `index unauthorized` (3), and small long-tail items (1-2 each).

## Security
- Every Gate 1 suite verifies refused users (student/outsider/unauthenticated); Rails authorization order and 401/403/404 behavior are preserved verbatim.
- Gate 2 caught a visibility bug in `progression::filter_tags_for_da`: a `WikiPage` backed by an `Assignment` with `only_visible_to_overrides` (CYOE-locked) must be filtered via `vis_asgs`, not `vis_wps`. Fixed in `d4c00e5b2c2`.
- Gate 1 caught missing `LockInfo` (`missing_permission: "participate_as_student"`) on classic quiz `content_details` for teachers on non-public courses. Fixed in `c7e5b826ea0`.

## Cost
| Item | Value |
|---|---|
| Wall-clock (UTC) | `2026-11-26T19:35:18Z` – `2026-11-26T23:50Z` (coding & gates finished `21:55Z`; rest waiting on shared `commit.lock`) |
| Ruby lines (`route-groups.md`) | `8733 (6236)` |
| Rust + Gate 1 lines added | `4,868 insertions / 379 deletions` across 5 commits |
| Commits | `6aeea955c2d`, `c7e5b826ea0`, `56db2e48762`, `d4c00e5b2c2`, `06610cf788a` |
| Shared-layer changes | `c7e5b826ea0` (`rust/crates/serializers/src/context_module.rs`, backwards-compatible) |
| What slowed us | Shared checkout breakage from concurrent workers (built in `/scratch/wt/w10-modules`), heavy `/scratch/wt/commit.lock` queue (~45 queued commits, ~1.5h drain) |
