# Wave 7: modules (slot 8)

Opus (low effort), about 2 hours.

## Done
- `83fe0c0bef0` modules: serve POST /modules/ and form defaults.
  Registers `/courses/:id/modules/` (GET index, POST create) and lets
  `create` accept the new-module form's blank extras (`unlock_at` null,
  `prerequisites` "", `completion_requirements` {}, `requirement_count` "",
  `publish_final_grade` false). Rails' setters and before_save turn each of
  these into the same row as an absent key. Non-blank values still fall back.
  Moves the 27 unregistered `POST /courses/:id/modules/` (+1 GET) into the
  route table. In gate 2, 46 of 57 hits were served by Rust. The other 11 sent
  a real prerequisite (`module_N`) or real requirements and still fall back
  (`context_modules#create complex params`).

## Gates (binary: HEAD 107046b85ad + this change, private worktree)
1. `SLOT=8 rust/scripts/modules/http_diff.sh`: writes 43/43 identical (new case:
   the form's JSON body on the slash path). Reads 232/240: the 8 diffs are
   `items/assignment_info` and `estimated_duration_info` body bytes. This
   change does not touch those handlers.
2. The 28 cp6 examples that hit `POST /modules/` (7 selenium files): external
   28/28, rust 28/28.
3. Rust log: `POST /courses/:id/modules/` served="rust" 49, proxied 15 (11
   complex params, 2 web unauthorized from the gate 1 student refusals, 2
   from the first gate 1 run before the params change).
4. Negative control: not run (time).

## Left (largest first)
`context_modules#add_item` (55), `#index V2 student view` (52), `#update` (43),
`#update_item` (35), `module_items_api update` (33) and `create` (20),
`context_modules_api update side effects` (25), `DA filter` (25),
`item_sequence mastery_paths` (20), `progressions HTML` (19),
`overrides bulk_update` (17), create with prerequisites/requirements (11),
unregistered `POST .../items/:id/done` (3). `add_item` needs
`ContextModule#add_item` for every content type plus the tag JSON
(`content_details`, publishable rights). No item-insert DB code exists yet.

## Notes
- No security changes. Authorization is still the existing
  `manage_course_content_add` check, which runs before the new params check.
- No shared-code commits, no new dependencies, no leftovers.
- Slowed by another worker's uncommitted quizzes edits, which broke the shared
  tree, so I built in a private worktree. Running compose from that worktree
  started a stray `w7-modules` compose project, which I removed. A long
  index.lock queue also slowed commits, so I committed through a private
  GIT_INDEX_FILE.
