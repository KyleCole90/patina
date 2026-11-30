# Wave 14: modules-migrations (slot 7)

17 of the area's 20 cp13 proxied requests are now served by Rust. The other 3 (`item_redirect` for external tool items) wait on the LTI launch in slot 1's area.

## Ported (cp13 requests)
- `batch_update_context_modules content item sync` (5): `publish_items!` and `unpublish_items!` for wiki page tags. The page, its version and its other tags are synced through the new shared `apply_wiki_publish`. As in Rails, no user is passed, so the page keeps its `user_id`.
- `migration_selection external tools` (4): the legacy import page fills `SELECT_OPTIONS` and `EXTERNAL_TOOLS`. It calls slot 12's `serialize_tools`, which is now `pub(crate)`.
- `content_tag locked_for progression check` (3): locks on contentless tags come from the progression the handler just evaluated. Observers count as having access.
- `attachment locked by module prerequisites` (1): `files#api_show` resolves module-gated tags through `modules::progression` and retries. The policy reads `FilesFacts.gated_tag_locks`. This also fixed the explanation text: `hasn't` is now `hasn&#39;t`, as Rails escapes it.
- `content_details wiki_page locked_for non-admin` (1): wiki pages get per-tag module state, so they use the same `module_status` check as topics.
- `item_sequence mastery_paths active rule` (1): `rules_data` with raw `Assignment#as_json` models, plus `build_path_data` (`modules_tab_disabled` comes from `compute_course_tabs`) and `check_if_processing`.
- `module_items_api create discussion` (1) and `module_redirect empty module flash` (1). The second sets the flash cookie.
- Also fixed: `assignment_ids_with_submissions` now counts only submissions with a `submission_type`, as Rails does. Before, `unpublishable` was false for a graded item that had no submission.

## Commits
`89843a24a08` lti visibility, `58a0a97546b` policy, `c43f99e10fa` files, `04dd2a7f5b7` migrations, `7611ac90f97` modules, `4be8730f4f3` submissions and courses visibility, `6074ffc3992` modules. The commits that change other areas' files are visibility or backwards-compatible changes only: lti, submissions, courses/tabs, files, and the policy files facts.

## Gates (slot 7)
1. **HTTP parity**: `rust/scripts/modules-migrations/w14/diff.sh` gives 28/28 identical. It compares rows: modules, tags, pages, version YAML, progressions and stream items.
   - Allowed differences: the setup builds the two courses one after the other, so ids and second-precision timestamps are normalized. Version YAML is compared as a sorted set of lines with zone lines dropped, because the shared page encoder orders keys differently and writes no anchors.
2. **Check suite**: 0 failures in rust mode.
   - API specs: `context_modules_api` 98, `context_module_items_api` 121, `files_controller_api` 144, `content_migrations_api` 59.
   - Selenium specs: `content_migrations` 20, perf student 93, `progressions` 21, `add_module_items` 21, `context_modules_teacher` 66, perf teacher 132, `context_modules` 49, v2 `items_teacher` 43.
   - External mode failed only 2 drag-and-drop examples in perf teacher, both known flakes.
3. **Served by Rust**: none of the reasons above fell back during gate 2. The only remaining fallback in the area is `item_redirect html/external content type`, 3 requests in the student and progressions specs.
4. **Negative control**: I forced gated attachment tags to resolve as open. Gate 1 went to 22/24: both student gated-file cases diverged. `files_controller_api` `[1:1:4]` ("locked by a context module that is not yet complete") failed. I reverted the change.

## Left
- `item_redirect` for `ContextExternalTool` tags (3): Rails runs these through the same `content_tag_redirect` tool launch as `assignments#show external_tool`, which slot 1 owns and hasn't landed yet. This is a blocker on another area's code.
- Debug builds overflow a tokio worker stack in `item_redirect` during selenium runs. Run selenium gates on the release musl build.

## Cost
Started 08:30Z and ended about 17:30Z UTC (2026-11-30). The modules group covers 5,285 Ruby lines (route-groups.md). My commits add 1,072 lines and remove 211, scripts included. What slowed me: release builds took 20 to 40 minutes under load, and one gate run failed because the slot 7 containers vanished partway through.
