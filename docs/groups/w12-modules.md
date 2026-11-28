# Wave 12 modules (slot 8)

Round 1 (4 commits) moved about 45 cp11 fallback requests in this area; round 2 (1 commit) about 25 more (estimates; checkpoint 12 will measure): module-gated assignment locks, modal menu tools, and `content_details` for ungraded topics and plain quizzes. They also fix 2 progression-row drifts.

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

## Round 2
5. `4822db302fb` modules (+ shared `serializers/context_module.rs`):
   - ExternalUrl item redirects now render `url_show`, and `lock_explanation` when the module locks the item. They do the same writes as Rails: progression evaluate and uncollapse, `asset_user_accesses`, and `must_view` (6).
   - `add_item` for external tools (7): the `ToolFinder.from_url` cases where the context chain has only LTI 1.1 tools. A preferred tool whose host matches is used; with no host match, the tag gets content id 0. Any other URL match falls back. Tool items also store `link_settings` from `item[iframe]`.
   - `include[]=mastery_paths` returns `null` unless conditional release is on, a `student_id` is given, and the course has rules (5 left with rules).
   - The course-pace guards on `reorder_items` and `add_item` now fall back only when the course has published paces, because only those trigger `update_course_pace_module_items` (5).
   - Quiz and topic `content_details` now decide module locks from their tags' modules, and from the evaluated progression for gated tags in the current module.
   - The API `module_item_redirect` marks `must_view`, and `unlock_at` accepts Ruby's `Time#to_s`.
   - Gate 1:
     - `rust/scripts/modules-url-show` 9/9 identical (pages plus progression and asset-access rows, refused outsider, mastery JSON).
     - `rust/scripts/modules/add_item_diff.sh` 23/23 identical, with identical `content_tags` rows.
   - Gate 2: all 0 failures in both modes (external vs rust):

     | Spec | Examples |
     |---|---|
     | `performance_update/context_modules_student_spec` | 93 |
     | `context_modules_progressions_spec` | 21 |
     | `context_module_items_api_spec` | 121 |
     | `context_modules_api_spec` | 98 |
     | `course_modules2_add_module_items_spec` | 21 |
     | `performance_update/context_modules_teacher_spec` | 132 |
     | `context_modules_teacher_spec` | 66 |
     | `coursepaces_modal_spec` | 35 |

   - Gate 3: module routes 1199 rust / 52 proxied on the final binary.
   - Gate 4: I made `url_show` skip `read_action`. The http case then diverged on its `must_view` progression rows (8/9). I reverted the patch.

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
  - The V2 collapse-debounce race (7, plus the `assignments#show` twin): spec timing.
  - Duplicate deep copy (11 + 10): `Assignment#duplicate` is unported.
  - `add_item discussion stream items` (5): `stream_item_recipients` is unported.
  - `batch_update content item sync` (5): needs WikiPage and Assignment `publish!` with their versions and notifications (pages and assignments areas).
  - `module_redirect empty module flash` (1): needs a flash writer (session, slot 16).
- **Remaining tail**:
  - Mastery paths with CR rules (5)
  - Attachment `usage_rights` (5)
  - Quiz `content_details` with overrides or manual unlocks (3)
  - API create and update of external-tool items (2 + 4)
  - Invalid completion requirement (1)
  - Horizon and public modules pages (2 + 1)
  - DA visibility on module item show (1)
- **Not mine**: the classic module-locked assignment page (slot 7), and the locale and site-admin hits on other areas' routes.

## Cost
| Item | Value |
|---|---|
| Wall clock (UTC) | round 1: 2026-11-27 ~15:30 to ~21:30; round 2: ~21:50 to 2026-11-28 ~03:30 |
| Rust lines | round 1 ~600/+115-; round 2 ~560 insertions over 8 files; Gate 1 scripts in `rust/scripts/modules-*` |
| Shared-layer changes | `serializers/assignment.rs`, `serializers/context_module.rs`, `lti.rs`/`lti_apps.rs` (visibility), `assignments/pages.rs` |
| What slowed me | The host was out of memory with a load of ~80, so each release build took 20 to 40 minutes. A stale Rails cache after fixture truncation needed a server restart. |
