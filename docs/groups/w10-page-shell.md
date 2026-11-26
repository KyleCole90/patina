# Wave 10: page-shell (slot 3)

2026-11-26, 19:34 to 22:26 UTC.

## Done
Total moved: ~260 cp9 requests across 7 targets (plus 1 shared DB prerequisite for `page views`).

1. **`custom help links yaml`** (60 cp9 reqs) — `f9b3df06aa2`
   - Handled nil (`---\n`) and empty YAML in `account_help_links` (`routes/chrome.rs`) plus `ActiveSupport::HashWithIndifferentAccess` saved custom links.
   - Gate 1 (`rust/scripts/page-shell/help_links_diff.py`): 13/13 same, 0 differ, 11/13 served by Rust (2/2 refused students on `/accounts/:id/settings` fell back).
   - Gate 2 (slot 3, external vs rust): `help_dialog_spec.rb` 12/12, `admin_settings_announcements_spec.rb` 10/10, `account_admin_settings_spec.rb` 28/28 (50/50 identical).
   - Gate 3: `served="rust": 702` (`/settings`: 48), `custom help links yaml` fallbacks: 0.

2. **`Shell` UTC/en and default `allowed_services`** (~31 cp9 reqs: ~25 user locale/tz + ~6 root services) — `a94e6e4c609`
   - Shared file: `rust/crates/web/src/page/shell.rs` (backwards-compatible).
   - Accepted explicit `"UTC"`/`"Etc/UTC"` time zones, `"en"` locales, and `allowed_services` strings leaving the 5 built-in services at defaults (e.g. `"+analytics"`, `"-avatars"`).
   - Gate 1 (`rust/scripts/page-shell/shell_parity_diff.py`): 8/8 same, 0 differ, 5/8 served by Rust (refused outsider, non-UTC, non-en users fell back).
   - Gate 2: `terms_of_use_spec.rb` 9/9, `analytics_2.0_spec.rb` 7/7 (2 pending in both), `authorization/auth_spec.rb[1:1:1]` 1/1 (17/17 identical).
   - Gate 3: `served="rust": 165`, 0 `root locale, time zone or services` and 0 `user locale, time zone or pronouns` fallbacks during Gate 2.

3. **`GET /api/session` (unregistered 404)** (51 cp9 reqs) — `d6a1e72126a`
   - Ported Rails `ExceptionsApp` 404 in `routes/chrome.rs`: XHR/explicit JSON gets 404 JSON (`{"errors":{"base":"Unexpected error, ID: unknown"},"status":"404 Not Found"}`, `Vary: Accept`), logged-in HTML gets the 404 layout with `not_found_index` bundles and `ENV.SENTRY_BOOT_MESSAGE`, anonymous HTML falls back.
   - Gate 1 (`rust/scripts/page-shell/api_session_diff.py`): 5/5 same, 0 differ, 4/5 served by Rust.
   - Gate 2: `block_content_editor_spec.rb[1:1]` 1/1 in both modes.
   - Gate 3: `served="rust"` for `/api/session`: 4.

4. **`HTML login error page` (12) + `login/canvas incoming session flash` (7)** (19 cp9 reqs) — `2f298592c5a`
   - Ported incoming flash rendering (`ENV.notices`) on `GET /login/canvas` and the 400 HTML login error page on `POST /login/canvas` in `routes/auth/{login.rs,login_pages.rs}`, pre-checking renderability before mutating lockout state.
   - Gate 1 (`rust/scripts/page-shell/login_flash_diff.py`): 4/4 same, 0 differ, 4/4 served by Rust.
   - Gate 2: `login_logout_spec.rb` 11 examples, identical in both modes (10 pass + same pre-existing external-mode failure at line 105 `trusted referer`, excluded from check-suite).
   - Gate 3: `served="rust"` for `/login/canvas`: 22, 0 login error or incoming flash fallbacks.

5. **`LTI tools` (`module_index_menu`, `module_group_menu`, `migration_selection`)** (~29 of 75 cp9 reqs) — `fc9be0f8e8a`
   - Shared file: `rust/crates/web/src/page/rce.rs` (backwards-compatible).
   - Added the 3 placements to `SUPPORTED_TOOL_PLACEMENTS`; module HTML handlers already render module menu tools and migration handlers already guard legacy `migration_selection`.
   - Gate 1 (`rust/scripts/page-shell/lti_tools_diff.py`): 5/5 same, 0 differ, 4/5 served by Rust (refused outsider fell back).
   - Gate 2: `context_modules_menu_tools_spec.rb` 23/23 in both modes.
   - Gate 3: `served="rust"` for `/modules`: 39.

6. **`account outside the domain root`** (15 cp9 reqs) — `51e69b8f34d`
   - Shared file: `rust/crates/web/src/page/context.rs` (backwards-compatible opt-in `AccountShell::load_any_root`).
   - Opted `routes/accounts/pages.rs` (`course_user_search`) into `load_any_root` and matched Rails' `can_create_dsr` returning `null` when `enable_dsr_requests` is absent from `Feature.definitions`.
   - Gate 1 (`rust/scripts/page-shell/any_root_account_diff.py`): 3/3 same, 0 differ, 2/3 served by Rust (refused user on other root fell back).
   - Gate 2: `new_course_search_spec.rb` 15/15 in both modes.
   - Gate 3: `served="rust": 119` (`/accounts/`: 60), 0 `account outside the domain root` fallbacks.

7. **`+avatars` service and `root_settings[:avatars]`** (~55 of 62 cp9 reqs) — `190d03a467a` (DB helper `users::avatar_info`) + queued commit `page: support root +avatars service and avatars setting`
   - Shared files: `rust/crates/db/src/users.rs` (`190d03a467a`), `rust/crates/web/src/page/{shell.rs,env.rs}` (backwards-compatible).
   - Resolves `avatar_url` per `User#avatar_url` (`enabled`, `enabled_pending` approved vs submitted, `sis_only`, `disabled`; falls back on gravatar or attachment/external thumbnail/file URLs) and emits `ENV.current_user.avatar_is_fallback`.
   - Gate 1 (`rust/scripts/page-shell/avatars_diff.py`): 6/6 same, 0 differ, 5/6 served by Rust (refused student on `/accounts/:id/avatars` fell back).
   - Gate 2: `admin_avatars_spec.rb` 18/18 in both modes; `speedgrader_comments_spec.rb` 27 examples, identical in both modes (26 pass + same pre-existing external-mode failure at line 51 `#media_comment_button`, excluded from check-suite).
   - Gate 3: `served="rust": 349` (`/avatars`: 32, `/speed_grader`: 62), 0 `root locale, time zone or services` and 0 `root account setting` fallbacks.

8. **`page views` DB prerequisite** — `cd0437f3c00` + `560bdc71f7c` (`register lib.rs: pub mod page_views;`)
   - Shared file: `rust/crates/db/src/page_views.rs` (`PageViewMode`, `mode`, `NewPageView`, `insert`, `filter_uri` matching `LoggingFilter.filter_uri[0, 255]`).

## Left
- **`page views`** (67 cp9 reqs): DB layer (`canvas_db::page_views`) is committed and registered. Layout/API wiring (`page/layout.rs`, `api/mod.rs`, `routes/{chrome,dashboard,inbox,users}.rs`) was deferred because slot 2 held uncommitted edits on `page/layout.rs` and `routes/dashboard.rs`; templates patch and Gate 1 script (`page_views_diff.py`) are saved in `/scratch/wave10-leftovers/page-shell/target3-page-views/`.
- **`user locale, time zone or pronouns`** (~53 remaining of 78 cp9 reqs): ~46 on `/calendar2` (non-UTC user time zone; needs opt-in `Shell::load_tz` + `routes/calendar/pages.rs`, which slot 2 was editing) plus non-English locales and user pronouns.
- **`LTI tools`** (~46 remaining of 75 cp9 reqs): `module_menu_modal`, `module_index_menu_modal`, `course_assignments_menu`, `assignment_selection`, LTI 1.3 / developer-key tools.
- **`course state or root`** (~25 cp9 reqs): non-wiki-page course handlers not yet audited for `CourseShell::load_any_root` + deleted-course 404.
- **`CSRF token`** (15 cp9 reqs): `quizzes#backup` (6) and `assignments#selection_test` (2) skip CSRF in Rails; `POST /api/graphql` (5) and `POST /api/v1/courses/:id/assignments.json` (2) return 422 JSON for bad CSRF when `in_app?`.
- **`brand_config`** (11 cp9 reqs), **`session state`** (10), **`k5 user`** (6), **`masquerading`** (6), **`observer links`** (4).

## Security
- Every Gate 1 parity script includes refused/unauthorized users; refusals remain identical to Rails (falling back to Rails or returning exact 401/404).
- `AccountShell::load_any_root` is strictly opt-in, scopes policy evaluation to the target account's own root account (not domain root), and leaves domain-root admins with no elevated rights on foreign root accounts.
- `POST /login/canvas` pre-checks `can_render_login_error` before mutating lockout counters so failed logins that fall back to Rails never double-increment lockout state.
- `+avatars` falls back to Rails for gravatar and attachment/external thumbnail or file download URLs (`file_association_access` / cross-domain rewrites) rather than widening or mis-rewriting avatar access.
