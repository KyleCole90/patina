# Wave 7: page-shell (slot 3)

Opus, start 20:29 UTC, porting stopped ~21:30 UTC on 2026-11-25
(the commit waited ~70 min for the shared index lock).

## Done
- `non-form request body` (78 in cp6): `api::parse_params` now parses
  `multipart/form-data` text fields like Rack (`Params::with_multipart`
  in `api/params.rs`). A part with a filename, a Content-Type, an
  escaped or empty name, non-UTF-8 bytes, or over 128 parts still falls
  back. Shared `api/` change, backwards-compatible (form and JSON
  bodies are untouched). Commit d89a69c70df (+81 Rust lines, plus
  the gate scripts).
  These requests now reach their handlers, which fall back for their
  own reasons in other areas (`context_modules#add_item web write`,
  `module_items_api create write`, `discussion_entry#add_entry ...`).

## Gates
1. `SLOT=3 rust/scripts/page-shell/multipart_run.sh`: 4/4 same. A
   multipart entry and a nested-key entry (both reach the handler,
   then fall back in discussions), an outsider refused (403, served by
   Rust), and a file part (still proxied; status compared only).
2. both-modes slot 3: course_modules2_add_module_items 21/21 external,
   21/21 rust; people_settings 20/20 external, 20/20 rust. `params`
   unit tests and `table_tests` pass.
3. Rust log during gate 2: 518 rust / 44 proxy, 0
   `non-form request body`. Top fallbacks are other areas'
   (add_item 11, module_items_api create 10, enroll_users 6,
   user_lists `database error` 6, which cp6 also had).
4. Negative control: not run (time).

## Left, and why
- `GET /api/session` (51): Rails renders the full layout 404 page via
  `rescue_action_in_public`, writing an ErrorReport and
  `session[:last_error_id]`. Needs a shared 404-page port; not started.
- `CSRF token` (17): Rails' InvalidAuthenticityToken path writes an
  ErrorReport and may reset the session. Kept.
- `course state or root` (77), `user locale, time zone or pronouns`
  (72), `LTI tools` (64), `root account setting` (64), `root locale,
  time zone or services` (62): all in `page/shell.rs`, `env.rs`,
  `layout.rs`, `context.rs` and `nav_header.html`, which slots 1 and 2
  had uncommitted edits in all session. Committing there would sweep
  their work. Next step for `root account setting`: support
  `help_link_name` (escaped, nav + ENV) and `help_link_icon` = help.
- `masquerade permission check` (12): blocked as in wave 5.

## Security
No authorization changes; the parser only widens which bodies reach
handlers that already run every before_action check (refused-user
case verified).
