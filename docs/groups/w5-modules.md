# Wave 5: modules (slot 6)

Gemini ran this worker until a quota error cut it off about 2h20m into the box. Its context was lost, and Opus took over at 2026-11-24 22:00 UTC. The takeover ended at 2026-11-25 01:45 UTC.

## Leftovers
- Gemini left two untracked files that were never wired in: `html_views.rs` (2,965 lines) and `web_writes.rs` (1,297 lines). They called about 35 `modules_rows` functions that it never wrote.
- `html_views.rs` was discarded because it could not be verified in the box. A copy is in `/scratch/wave5-cancelled/modules-discarded/`.
- `web_writes.rs` was cut down to the actions that could be verified. Its non-JSON 400 path on create was wrong: Rails does not require a name on web create.

## Commits
- e963326f829: `assignment_info` read `discussion_checkpoints` from the course, but it is an Account flag. Rust dropped `sub_assignments`, so 4 checkpoint examples failed in rust mode. The flag came from Gemini's dc5a1ef1ce5.
- 7836fbd5d85: Rust now serves web create, `reorder_items`, and POST with `_method=delete` for modules and items. It adds 4 db helpers in `modules_rows`. The parity script gained a checkpoint fixture, a check on reorder order, and progressions compared as a set (Rails has no ORDER BY there).
- No shared-code commits. The only change outside my own files was opening up 4 functions in my own `web_actions.rs`.

## Gates (gate 2 on the 22:00 HEAD plus my changes; gates 1 and 3 rerun on 7836fbd5d85)
1. HTTP parity: reads 240/240 and writes 42/42 identical. The only allowed difference is progressions order.
2. Check suite: 8 spec files that hit the changed routes, 472 examples, run in both modes. External: 0 failures. Rust: 1 failure, course_modules2_teacher[1:13:3]. That example is a collapse done through GraphQL and hits no modules route; it passed on rerun, so it is flaky. Before the fix, rust mode had 4 checkpoint failures.
3. Served by Rust during gate 2:
   - `reorder`: 46 rust (0 before).
   - POST `modules/items/:id`: 11 rust (`_method=delete`) and 16 proxied (`_method=put`).
   - POST `modules/:id`: 2 rust.
   - `assignment_info`: 622 rust (it was already served by Rust; it now returns the right body).
   - Create: 27 proxied. The suite posts to `/modules/` with a trailing slash, which has no Rust route yet.
4. Negative control: I reversed the reorder positions. The parity script then reported `web_reorder_items order` as a DIFF, and I reverted the change. The old script normalized `position` and missed this; that was fixed.

## Still fallbacks
- Index HTML (429 requests), `items_html` (255), `bulk_items_html` (18), `module_html` (3): ERB rendering. The discarded Gemini draft would need about 20 new queries.
- `add_item` (50), `update_module` and `update_item` through PUT or `_method=put`: no verified insert or update paths for tags or modules.
- Create with a trailing slash, or with unlock_at, prerequisites, completion requirements, requirement_count, or a blank name: Rails keeps a blank name, and the others need time zone and YAML handling.
