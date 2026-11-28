# Wave 12 modules (slot 8)

Round 1 (4 commits) moved about 45 cp11 fallback requests in this area; round 2 (1 commit) about 25 more; round 3 (1 commit) about 20 more; round 4 (2 commits) about 12 more (estimates; checkpoint 12 will measure): module-gated assignment locks, modal menu tools, and `content_details` for ungraded topics and plain quizzes. They also fix 2 progression-row drifts.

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

## Round 3
6. `06e4107d1d0` modules (+ shared `serializers/context_module.rs`):
   - `include[]=mastery_paths` with rules (5): Rails' `rules_data` for the student (trigger score -> matching ranges and sets, `selected_set_id`, `locked`), with each association's `model` as `assignment_json` (`mastery_paths.rs`).
   - File `content_details` includes `usage_rights` with its JSON root (5).
   - Quiz and ungraded-topic `content_details` now render module locks from the tag modules and the evaluated progression (3).
   - API create and update of external-tool items go through the same LTI 1.1 `ToolFinder` subset as `add_item`, with `link_settings` (2 + 4).
   - The single-item create with an invalid completion requirement saves the tag, then returns Rails' 400 errors hash (1).
   - Public horizon modules index and show work for anonymous users. Horizon item show marks `must_view` (2 + 1 + 1).
   - Module item show checks DA for graded items (1).
   - The evaluator no longer falls back in CR courses when the student has no pending targets.
   - The items index fills `module_tag_locks` from the progression, so assignment `content_details` in a gated module don't need Rails.
   - Gate 1: `rust/scripts/modules-tail` 17/17 identical (reads, the horizon read-action rows, API writes into twin modules with identical `content_tags` rows).
   - Gate 2, external vs rust:

     | Spec | External | Rust |
     |---|---|---|
     | `context_module_items_api_spec` | 121/121 | 121/121 |
     | `context_modules_api_spec` | 98/98 | 98/98 |
     | `course_modules2_student_spec` | 43/43 | 43/43 |
     | `performance_update/context_modules_teacher_spec` | 132/132 | 132/132 |
     | `context_modules_progressions_spec` | 21/21 | 21/21 |
     | `conditional_release_spec` | 14/14 | 14/14 |
     | `performance_update/context_modules_student_spec` | 93/93 | 91/93 |

     The 2 Rust-only failures (`[1:1:1:1:8]`, `[1:1:1:2:1]`) are not from this diff. Slot 7's `77208b9bcaa` now serves the classic module-locked assignment page, but it doesn't add the `prerequisites_lookup` JS bundle, so `#module_prerequisites_list` never fills. My diff doesn't touch `assignments/`, and these examples passed in rounds 1 and 2 before that commit.
   - Gate 3: module routes 1758 rust / 43 proxied. The attachment cases now stop at the separate `content_details attachment thumbnail_url` and `lock_for non-admin` fallbacks.
   - Gate 4: I forced `mastery_paths` to `null`; both mastery cases diverged (15/17). I reverted the patch.

## Round 4
7. `a640e864f46` ctx (shared, additive): `Ctx::test_host` from `X-Canvas-Test-Host` in test mode, read like `X-Canvas-Test-Rcs-Host`.
8. `1a9ee510fb0` modules (+ shared `serializers/context_module.rs`):
   - Student file `content_details`:
     - `thumbnail_url` is `Thumbnail#local_storage_path` on the `HostUrl.default_host`, or `null` without a thumbnail. Media objects (Kaltura) still fall back.
     - Folder chains drive `hidden` and `Folder.is_locked?`.
     - `Attachment#locked_for?` covers manual locks, dates, and module locks.
   - Quiz `content_details` with overrides use the quiz's assignment override dates. A manual unlock clears the lock. Quiz-only overrides on practice quizzes still fall back.
   - Bulk create and update with an invalid completion requirement keep the tag. Bulk reports the error in `errors`; update returns the 400 errors hash.
   - `content_tags_for` with pending CR targets puts the released target tags ahead of the visible ones.
   - `ToolFinder.from_url` URL matching (exact, query-subset, domain) among LTI 1.1 tools, in Rails' order. A tie between matching tools falls back, because Rails' order has no tiebreak. LTI 1.3 tools stay a blocker: they need context controls and `Lti::ResourceLink` creation, which is slot 13's LTI code.
   - Gate 1: `modules-tail` 24/24 identical. With `X-Canvas-Test-Host` sent, all 23 API requests were served by Rust.
   - Gate 2: the round-3 spec set again.
     - Every file passes in both modes, except the 2 Rust-only `context_modules_student_spec` examples that come from slot 7's missing `prerequisites_lookup` bundle (reported above).
     - One `context_modules_teacher_spec` drag-and-drop example (`[1:4:6:3:3]`) failed in external mode only and passed in Rust mode.
   - Gate 3: module routes 1773 rust / 35 proxied. No file, quiz, mastery or CR fallbacks remain.
   - Gate 4: I dropped the folder-hidden check. All 4 file cases diverged (20/24), and I reverted the patch. A first attempt (locked-file check) did not bite, because students are not shown locked files.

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
  - Kaltura media-object thumbnails
  - Quiz-only overrides on practice quizzes
  - Ties among matching LTI 1.1 tools (Rails has no deterministic order)
- **Slot 13**: the LTI 1.3 `ToolFinder` cases (context controls, `Lti::ResourceLink`).
- **Slot 7**: the `prerequisites_lookup` bundle on the classic module-locked page (see the round 3 Gate 2 note).
- **Not mine**: the classic module-locked assignment page (slot 7), and the locale and site-admin hits on other areas' routes.

## Cost
| Item | Value |
|---|---|
| Wall clock (UTC) | round 1: 2026-11-27 ~15:30 to ~21:30; round 2: ~21:50 to 2026-11-28 ~03:30; round 3: ~03:40 to ~09:30; round 4: ~09:40 to ~16:00 |
| Rust lines | round 1 ~600/+115-; round 2 ~560 insertions over 8 files; Gate 1 scripts in `rust/scripts/modules-*` |
| Shared-layer changes | `serializers/assignment.rs`, `serializers/context_module.rs`, `lti.rs`/`lti_apps.rs` (visibility), `assignments/pages.rs` |
| What slowed me | The host was out of memory with a load of ~80, so each release build took 20 to 40 minutes. A stale Rails cache after fixture truncation needed a server restart. |
