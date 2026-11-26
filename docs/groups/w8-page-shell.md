# Wave 8: page-shell (slot 3)

Opus low, 2026-11-26, about 05:20 to 08:00 UTC (porting ended ~06:25;
the rest was the commit queue).

## Done
- `root account setting` (64 in cp7, all `GET /accounts/:id/settings`):
  `Shell` now reads `help_link_name` (escaped like ERB, nav header and
  ENV) and `help_link_icon` (one of the five `shared/svg` partials
  `_new_nav_header` renders: help, information, folder, cog,
  lifepreserver). Other icons (Rails' `svg_icon` path) and non-string
  names still fall back under the same reason. `kill_joy` and `avatars`
  still fall back. Shared `page/` change, backwards-compatible: default
  output is unchanged. **Not committed**: gates passed, but
  `commit-paths.sh` was killed twice by my shell time limit (15 min,
  then 60 min). HEAD moved before each guard build finished (6
  rebuilds). The patch (~40 Rust lines plus gate cases) and its commit
  message are in `/scratch/wave8-leftovers/page-shell/`
  (`help-link.patch`, `commit-msg.txt`). Apply the patch on HEAD and
  commit with no time limit.

## Gates
1. `SLOT=3 rust/scripts/page-shell/run.sh`: setup now gives the root
   account a name that needs escaping (`Get <Help> & "more" / 'now'`)
   and icon `cog`. 16/17 same, 17/17 served by Rust. The one diff is
   `/accounts/:id/settings` itself, from slot 11's
   `routes/accounts/settings_page.rs`, and none of it is about the help
   link: an extra `authenticity_token` input, a leading space in the
   crowdsourced-locale tooltip, and time labels (`1am` against Rails'
   `1:00am`). The same diffs show up on any root settings page Rust
   already serves. Reported to users-accounts, not fixed here.
2. both-modes slot 3, `help_dialog`, `admin/admin_settings_tab`,
   `terms_of_use` (57 check-suite ids): 57/57 external, 57/57 rust.
3. Rust log (gates 1 and 2): 957 `served="rust"`, 0
   `root account setting`. Top fallbacks were other areas':
   `accounts#settings custom_help_links` 36 (slot 11), `root locale,
   time zone or services` 5, `user locale, time zone or pronouns` 4.
4. Negative control: not run (time).

## Left, and why
- `course state or root` (80) and unregistered `GET /api/session` (51):
  both need Rails' `rescue_action_in_public` 404 page, which means an
  ErrorReport row, `session[:last_error_id]`, and the layout's 404
  template. That is a shared port and was not started.
- `LTI tools` (76): spread over modules, course home, migrations and
  external_tools pages. Each placement needs to render on its own page
  (`tools_supported` in `page/context.rs`), so it belongs to those areas.
- `user locale, time zone or pronouns` (71, calendar and dashboard):
  needs time-zone-aware date rendering on every page.
- `root locale, time zone or services` (62, mostly `/accounts/:id/avatars`):
  the avatars service changes the avatar markup on many pages.
- `DeveloperKey.default creation` (21, token APIs): creating the key
  runs DeveloperKey and binding callbacks and calls `Setting.set`.
  Rails also caches the setting in each process (`Setting.cache`,
  `@special_keys`), so a key Rust creates can leave Rails creating a
  second one. Kept as a fallback.

## Notes
- My first gate-1 attempt passed a wrong relative `CANVAS_RUST_BIN`,
  and docker created an empty root-owned `/home/scratch/cargo/...`
  directory. Removing it needs sudo; it is harmless.

## Security
No authorization changes. The custom name is HTML-escaped (`nav::esc`)
before it reaches the template, and ENV is encoded as JSON.
