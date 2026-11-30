# Wave 13 modules-migrations (slot 3)

3 commits moved 23 cp12 proxied requests to Rust: migrators with `migration_selection` tools 8, `reorder_items` with course paces 5, the modules index 401 page 3, the unregistered `GET /courses/:id/content_exports` 3, modules index with grading periods 2, and `convert_tag_overrides` 2.

## Commits
1. `1eb4acb2105` page (shared, 1 line): `rce::label_for` is `pub(crate)`.
2. `9916d87ce21` modules, migrations:
   - `migrators` lists LTI 1.1 `migration_selection` tools in `all_tools_for` order. Tools with 1.3, localized `labels` or non-ASCII names fall back.
   - `reorder_items` runs `ContentTag#update_course_pace_module_items` (in `pacing/writes.rs`): it creates or drops the pace items and queues a `course_pace_publish` progress and job per published pace.
   - The modules index renders `shared/unauthorized` (401) and the `HAS_GRADING_PERIODS`/`active_grading_periods` ENV. That removes the old `grading_periods` guard.
   - `content_exports#index` HTML (`exports_page.rs`) for a course with no exports yet. Test mode only, because the form has no `authenticity_token` with forgery protection off.
3. `bee8e9f01ef` modules: `convert_tag_overrides` (`OverrideConverterService`) turns non-collaborative group overrides into one ADHOC override. It writes the `versions` rows (simply_versioned) and the student rows with NULL `root_account_id`, as `upsert_all` does.

## Gates (slot 3; final builds on HEAD `540402d8aa2` and `1c93b5052d0` plus my changes; `/health_check` 200)
1. **HTTP parity**: `rust/scripts/modules-migrations/http_diff.sh` gives 15/15 identical, twice. It compares migrators (2 courses and a refused outsider), the modules index 401 page, exports (2 warning variants, quiz checklist), the modules index with grading periods (ENV + DOM for a teacher and a student), and `convert_tag_overrides` (student and outsider refused, missing module, tags, no tags). It also compares the reorder status and body plus the pace item, progress and job rows, and the override, student and version rows (version YAML with digits stripped).
2. **Check suite**, ids from `check-suite.txt`, external vs rust. All examples pass in rust mode:
   - `content_migrations` 20, `new_content_migrations` 18, `content_exports` 3, `coursepaces_modal` 35, `coursepaces_modal_blackout` 11 (external had 1 JS-error flake), `k5_course_grades_student` 21, `context_modules_student` 93, `context_modules_teacher` 66, `module_selective_release_teacher` 86.
   - Exception: `course_modules2_teacher` was 88/88 external and 86/88 rust. The 2 failures, `[1:13:3]` and `[1:14:3]` (V2 collapse after refresh), are pre-existing. They are in cp12 `rust-only.txt`, they fail with my pre-converter binary too, and they are w12's V2 debounce blocker.
   - The pagination specs are not in the check suite. They fail identically in both modes (the spec logs in a user who is not enrolled).
3. **Served by Rust** during gate 2: migrators 27 rust, reorder 9, `content_exports` 5, modules index 147, course home 45. The 4 remaining `migration_selection external tools` hits are the legacy (non-InstUI) import page, which cp12 never counted.
4. **Negative control**: I disabled the pace republish. Gate 1 went to 9/10: the progress and job rows vanished. I reverted the patch.

## Left, and why
- Duplicate deep copy (10 + 9): portable but large. `assignments/duplicate.rs` exists now. Pages and topics need `duplicate` functions exposed from slot 6's handlers (and horizon estimated durations). The plan is in `/scratch/wave13-leftovers/modules-migrations/LOG.md`.
- `add_item discussion stream items` (5): portable. It needs `discussions::topic_stream` re-exported (slot 6's `discussions.rs`), plus `should_send_to_stream` and the module lock checks.
- `batch_update content item sync` (5): needs WikiPage and Assignment `publish!` (w12 blocker).
- `item_redirect html/external content type` (3): a ContextExternalTool tag renders the full LTI launch, the same path as slot 1's `assignments#show external_tool`.
- Legacy import page tools (4, not in cp12): needs `external_tools_json` (the LTI `serialize_tools` env) from a page.

## Cost
| Item | Value |
|---|---|
| Wall clock (UTC) | 2026-11-29 ~17:00 to ~22:20 |
| Rust lines | +566/-24 over 3 commits; gate scripts in `rust/scripts/modules-migrations/` |
| Shared-layer changes | `page/rce.rs` (`label_for` visibility) |
| What slowed me | Release builds took 20 to 40 minutes at load ~40. A `pkill -f` pattern matched its own shell. The truncate keeps `versions`, so stale rows broke rerun parity until setup cleared them. |

## Pass 2 (2026-11-29 ~22:40 to 2026-11-30 ~01:30 UTC)
Three commits moved about 16 cp12 requests to Rust (estimate; the next checkpoint measures it): `add_item` discussion topics 5, item duplicate of plain assignments about 4, module duplicate of assignment, header and URL modules about 7. I needed no change to slot 6's files.

### Commits
1. `7a3acdb63de` modules: `add_item` serves discussion topics. Porting found that Rails never sends stream items here. `content_tags.workflow_state` defaults to `active`, so a new active tag has no saved workflow change, and `send_items_to_stream` does not fire. The only side effect is the clear: the topic's stream items are deleted when the module or the new tag is unpublished. That clear runs in test mode only; outside it, the request falls back.
2. `5586d9ac978` modules: the items API `duplicate` for plain assignments.
   - It uses `assignments::duplicate_assignment`, a `get_copy_title` port (`CopyTitle`), `insert_at(position + 1)` and `new_positions`.
   - `added_tag_json` is extracted from `add_item`'s renderer; `Map::retain` keeps key order.
   - Pages, topics, quizzes, peer-review sub-assignments and estimated durations fall back.
3. `30032df5b9d` modules: `ContextModule#duplicate` for modules of assignments, text headers and URLs that have no completion requirements and no outcome tags. `module_as_json_with_tags` is shared with `reorder_items`, and `move_module_position` is now `pub(super)`.

### Gates (slot 3; final build on HEAD `de6a0f78864` plus my changes; table_tests ok)
1. **HTTP parity**: `http_diff.sh` gives 31/31 identical, on the final binary and twice before it.
   - New cases: 7 `add_item` topic cases (published, draft and section-specific topics; published, unpublished and locked modules; graded topics). They compare stream items and instances, and `data`'s `could_be_locked` and `workflow_state`.
   - 5 item duplicate cases (title collisions, copy of a copy, attachment 400, student refused) and 4 module duplicate cases (twice, quiz module 400, student refused). They compare the tag, assignment, version, post policy, submission and module rows.
   - Allowed difference: the stream item `data` YAML format comes from slot 6's `build_topic_stream_item_yaml_ext`, which Rails can still load. The diff compares its fields, not its formatting.
   - Setup now runs `Version.delete_all`: the truncate keeps `versions`, and the restarted ids pick up stale rows.
2. **Check suite** (check-suite ids), 0 failures in both modes:
   - `add_item`: `context_modules_teacher` 66, `course_modules2_add_module_items` 21, `performance_update/context_modules_teacher` 132.
   - Item duplicate: `context_module_items_api` 121, `course_modules2_items_teacher` 43, `context_modules_estimated_duration` 4, perf teacher 132.
   - Module duplicate: `context_modules_api` 98, `context_modules_teacher` 66, `context_modules_spec` 49, perf teacher 132.
   - On the final binary I re-ran the two API specs in rust mode: 98/98 and 121/121.
3. **Served by Rust**: `add_item` POST 49 rust / 0 proxied. Item duplicate 14 rust / 7 proxied (sub-assignments 4, estimated duration 1, page or topic 2). Module duplicate 13 rust / 3 proxied (non-assignment items).
4. **Negative control**: I forced copy titles to skip the collision check. Gate 1 went to 22/31, and all 9 duplicate cases diverged. I reverted the patch.

### Left
- Page and topic duplicates (items 2, modules 3) need slot 6's duplicate handlers split into callable functions, plus attachment associations and estimated durations.
- Peer-review sub-assignment duplicates (4) need the sub-assignment copy in `assignments/duplicate.rs`.

## Pass 3 (2026-11-30 ~02:00 to ~06:30 UTC)
Every module duplicate in the gate runs is now served by Rust: 60 rust / 0 proxied, against 7 item and 3 module fallbacks after pass 2. That covers the remaining cp12 duplicate requests: peer-review subs 4, pages and topics 5, the estimated duration 1, and the checkpointed module 1.

### Commits
1. `2c8303177ad` assignments (slot 1's `duplicate.rs`, `api_crud.rs`, `assignments_store.rs`; minimal): with `peer_review_allocation_and_grading` on, `duplicate_assignment` copies the `PeerReviewSubAssignment` through `apply_peer_review_sync`. It writes the versions Rails' save order writes, and the sub's post policy.
   - The copy's position now counts only `type = 'Assignment'` rows (`Assignment.active`).
   - `course_feature_enabled` is now `pub(super)`.
   - `modules_rows` `has_sub_assignments` now counts only `SubAssignment` children.
2. `f79aabb65f7` pages (slot 6, refactor only): `duplicate_page_rows` is extracted from the duplicate handler and re-exported.
3. `88330bb1909` discussions (slot 6, refactor only): `duplicate_topic_rows` is extracted from the duplicate handler and re-exported.
4. `bf684b808b9` modules: `duplicate_content.rs` gives item and module duplicates a read-only `plan` and a `run`.
   - Wiki pages and ungraded topics are copied with their attachment links. This ports `associate_attachments_to_rce_object`: relative `/files/:id` links to course files the user can edit. The page version's `attachment_associations` list is rewritten to name the new links.
   - Pinned topics get the active pinned max + 1.
5. `407852c3304` modules + assignments: in horizon courses, assignment and page copies get the original's estimated duration; topic copies get none, as in Rails. The new `duplicate_assignment_in` takes the horizon state; `duplicate_assignment` is unchanged for slot 6's caller.
6. `05a0a12ca96` modules: graded topics copy their assignment, which gets no version of its own. Checkpointed topics recreate each checkpoint through `checkpoints::create_discussion_checkpoint`, then write `duplicate_of` and version 2, as Rails does.

### Gates (slot 3; final builds on HEAD `aefe416da02`, `c2d7f885634` and `ed276daed13` plus my changes; table_tests ok each time)
1. **HTTP parity**: `http_diff.sh` gives 41/41 identical on the final binary, and 39/39 three times on the binary before the graded-topic change.
   - New cases: peer review, page with a file link, plain topic, pinned topic, page again, graded topic, the horizon assignment and page, mixed module, checkpointed module.
   - They compare the assignment, page, topic, estimated duration, attachment association and version rows. Version YAML is compared with digits and UUIDs stripped.
   - Allowed difference: slot 6's page version encoder writes timezone objects without YAML anchors, so the diff normalizes anchor and zone lines.
2. **Check suite**, 0 rust failures in:
   - `context_module_items_api` 121, `context_modules_api` 98, `pages_api` 140, `wiki_pages_api` 55, `discussion_topics_api` 245, `discussions_index_page_teacher_v2` 29.
   - `context_modules_estimated_duration` 4, `course_modules2_items_teacher` 43, `context_modules_teacher` 66, perf teacher 132.
   - Flakes: `[1:1:1:7]` "deletes a module item" hit a selenium `URI::InvalidURIError` in rust mode twice. It passed alone in both modes and in a full 132/132 rust rerun. One external-only drag-and-drop failure was a known flake.
3. **Served by Rust**: item and module duplicates 60 rust / 0 proxied over the final runs. API topic duplicate 12 rust / 1 proxied (its existing graded-topic fallback in slot 6's handler).
4. **Negative control**: I dropped the attachment-link inserts. Gate 1 went to 22/37: the page rows diverged, and every later case in that course followed. I reverted the patch.

### Still left in my area
- `batch_update content item sync` (5): needs WikiPage and Assignment `publish!` from other areas.
- `item_redirect` for external-tool items (3): the full LTI launch (slot 1's `assignments#show external_tool` path).
- Legacy import page tool list (4, not in cp12): needs the LTI `serialize_tools` env from a page.
