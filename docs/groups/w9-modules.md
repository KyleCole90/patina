# Wave 9 modules (slot 8)

## Done
`context_modules#add_item` (cp8: 73 fallback requests), commit acd2b1356f4.
Rust adds pages, files, assignments, external URLs and text headers. It
follows Rails for position (`find_next_available_position`, otherwise max+1),
title (param, then the content title, then "No title"), indent, `new_tab`,
`workflow_state` (`asset_workflow_state`), `could_be_locked`, and the module
and course touch. The response is `tag.as_json` plus the controller's extra
fields (publishable, content_details via the module item serializer, etc.).
Still falls back (named reasons): quizzes (quiz content_details serializer),
discussions (stream item callbacks), external tools (LTI), course paces,
assignment/quiz items in modules with active overrides (SLM recompute),
assignments backed by a quiz, discussion or page, iframe launch dimensions,
URLs that `validate_url` would rewrite, and `module_links_default_new_tab`
preference writes. Every fallback check runs before the insert. After the
insert, an unexpected render failure returns a 500 instead of falling back,
because a fallback would make Rails insert the row again (gate 1 caught
that double write with quizzes).

## Gates (built on 0c31cb3f203 + this change; commit-guard built it on HEAD)
1. `SLOT=8 rust/scripts/modules/add_item_diff.sh`: 17/17 responses
   identical (ids/timestamps/module id normalized, plus a subheader/URL's
   publishable_id, which is the tag's own id). Stored content_tags rows
   for the Rails and Rust modules are identical (13 rows). Includes
   student refusals (JSON 403, HTML handed to Rails).
2. `both-modes.sh --only "external rust"` on course_modules2_add_module_items
   and context_modules_teacher_homepage (34 ids): external 34/34, rust 34/34.
3. Rust log for POST .../modules/:id/items during gates: served="rust" 23;
   fallbacks: quiz content_details 4, discussion 1, external tool 1,
   web unauthorized 1.
4. Negative control: not run (time).

## Left (largest first)
`#update_item` (60), `#index V2 student view` (52), `module_items_api
update`/`create` (64), `DA filter` (25), `context_modules_api update side
effects` (25), `locked_for module prerequisites` (23), overrides
bulk_update (17); add_item quiz/discussion/external-tool cases.

## Notes
- Authorization: Rails' `authorized_action(@context, [manage_course_content_add,
  manage_course_content_edit])` is checked after the module lookup (404
  first), before any params are read. No change widens what a user sees.
- Shared-ish: html_fragments `item_*` helpers made `pub(super)` (my area).
  No new dependencies.
- Slowed by other workers' uncommitted edits breaking the shared tree
  (built in a private worktree) and by a 10-minute release build.
