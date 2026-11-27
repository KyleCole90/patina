# Wave 12 modules (slot 8)

The 4 commits move about 45 of the 595 cp11 fallback requests in this area: module-gated assignment locks, modal menu tools, and `content_details` for ungraded topics and plain quizzes. They also fix 2 progression-row drifts.

## Commits
1. `2ab494e8ddf` serializers (shared, `assignment.rs`): `assignment_lock_info` used to lock on the first locked tag. It now uses Rails' `locked_by_module_item?` rule, which locks only when every tag is locked. The new `module_tag_locks` map answers prerequisite and sequential-progress modules. Without the map, the code falls back as before.
2. `63ae48aac67` lti (shared, slot 13): `lti1_launch_definition` is now `pub(crate)`.
3. `2564e18b31c` modules:
   - `gated_tag_locks` ports `available_for?` with `deep_check_if_needed`. It creates and evaluates progressions as Rails does.
   - `read_action` ports `context_module_action(:read)`.
   - The modal menu tools now go into `MODULE_TOOLS` launch definitions, the more menu and the index tools (12).
   - `content_details` now covers ungraded topics (7) and quizzes without overrides for non-admins (5, partly).
   - Duplicate now returns 400 for quiz modules and items that can't be duplicated.
   - **Evaluator drift fixes**: empty `requirements_met` and `incomplete_requirements` are stored as NULL, which is what Rails' `Serialized` type does with a default `[]`. `check_prerequisites` creates a progression for every active module, as `Finder.find_or_create_for_context_and_user` does.
4. `c25ff905016` assignments (slot 7's `pages.rs`): `assignments#show` gets the tag locks from modules, runs the read action, and fills the A2 `PREREQS` from `sequence_items_by_asset_id`, which is extracted from `item_sequence`. That removes the `module progression` fallback for students. New narrow fallbacks:
   - `module mark done`: `MarkDonePresenter` infers the module item, and the classic view has no mark-done rendering.
   - A test-mode-only `V2 modules reload 500ms debounce`.

## Gates (slot 8; final binary built on HEAD `593034573c0` plus my changes)
1. **HTTP parity**:
   - `rust/scripts/modules-locks`: 7/7 identical. It compares status, Location, `ENV` and the progression rows each request creates, for a student on unlocked, sequentially locked, prerequisite-locked and two-tag items, plus an observer, a teacher, and a refused outsider (401).
   - `rust/scripts/modules-menu-tools`: 6/6 identical (`ENV` + DOM): modules index for a teacher, a student and an outsider (401), course home for a teacher and a student, and `items_html`.
2. **Check suite**, external vs rust, ids from `check-suite.txt`, all 0 failures in both modes:
   - `assignment_locked_spec` 7/7
   - `performance_update/context_modules_student_spec` 93/93
   - `course_modules2_student_spec` 43/43
   - `context_module_items_api_spec` 121/121
   - `context_modules_api_spec` 98/98
   - `context_modules_menu_tools_spec` 23/23
   - `context_modules_external_tools_spec` 4/4

   Two intermediate Rust-only failures were fixed before commit: the mark-as-done inference, and the V2 collapse debounce reached through `assignments#show`.
3. **Served by Rust** (rust log of the final run):
   - `assignments#show`: 20 rust. Fallbacks: `locked` 8 (the classic view with a module lock, slot 7's renderer), `V2 modules reload 500ms debounce` 4, `module mark done` 1.
   - Modules routes: 514 rust, 12 proxied (index V2 debounce 7, ExternalUrl `item_redirect` 4, empty-module flash 1).
4. **Negative control**: I forced `gated_tag_locks` to report every tag open. `modules-locks` went to 5/7, with `ENV.PREREQS` diverging for the sequentially locked (a2) and prerequisite-locked (a3) students. I reverted the patch, and HEAD has no trace of it.

## Left, and why
- **Real blockers**:
  - `context_modules#index V2 student reload 500ms debounce` (7) and the new `assignments#show` twin: a spec timing race against the client's 500ms debounce, which Rust can't reproduce deterministically.
  - Duplicate deep copy (11 + 10): needs `Assignment#duplicate`, which no area has ported.
  - `add_item discussion stream items` (5): needs `stream_item_recipients`, which exists only partly in GraphQL code.
- **Not done, portable**:
  - `item_redirect` ExternalUrl/tool pages (6): `url_show` and the LTI launch HTML.
  - `add_item external tool` (7): `ToolFinder.from_url`.
  - `module_items_api mastery_paths` (5).
  - `reorder_items course_paces` (5).
  - `batch_update content item sync` (5).
  - Non-admin quizzes with overrides, manual unlocks or locks (3 left).
  - The 1-4 request tail in `fallbacks.txt`.
- **Not mine**: `course locale`, `root account locale` and `no site admin` hits on other areas' routes.

## Cost
| Item | Value |
|---|---|
| Wall clock (UTC) | 2026-11-27 ~15:30 to ~21:30 |
| Rust lines | ~600 insertions, ~115 deletions over 12 files, plus 2 Gate 1 scripts |
| Shared-layer changes | `serializers/assignment.rs`, `serializers/context_module.rs`, `lti.rs`/`lti_apps.rs` (visibility), `assignments/pages.rs` |
| What slowed me | The host was out of memory with a load of ~80, so each release build took 20 to 40 minutes. A stale Rails cache after fixture truncation needed a server restart. |
