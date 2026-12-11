# w21 accounts-shell (slot 17)

Area: `routes/accounts`, `routes/registration`, `routes/sis_jobs`, and `page/`.
Worktree base: `be5a2440620`.

## Counts

`Fallback(` lines in area (`git grep -c 'Fallback('`):

| area | before (`be5a2440620`) | after (`rust-port`) | delta |
|---|---:|---:|---:|
| `routes/accounts*` | 215 | 209 | -6 |
| `page/` | 169 | 152 | -17 |
| `routes/registration*` | 91 | 86 | -5 |
| `routes/sis_jobs*` | 56 | 24 | -32 |
| **area total** | **531** | **471** | **-60** |

The 3 newly ported unregistered routes (`sub_accounts#update`,
`disable_post_to_sis`, `plugins`) add 5 narrow Fallbacks of their own, so 65+
existing Fallbacks were eliminated (`jobs_v1.rs` and `page/locale.rs` are both
at 0).

`cp20` check-suite proxied hits owned by this area:
- `cp20-rust`: `observer picker outside a course` **9 -> 0** (all 9 eliminated).
- `cp20-proxied` owned by area: `javascript_csp` **1 -> 0**, `404 page format`
  **2 -> 0**.
- Unregistered Rails routes in area (`rust/oracle/route-coverage.tsv`):
  **3 -> 0** (`sub_accounts#update`, `disable_post_to_sis`, `plugins#update` +
  `plugins#index/show` and `/api/v1/plugins/:id`).

## Commits

- `581818940c2` `page: observer picker, javascript_csp, 404/500 formats`
  - Ported observer picker outside a course (`page/shell.rs`, `page/mod.rs`,
    `page/env.rs`, `page/layout.rs`): resolves observed students, drops stale
    `k5_observed_user_for_*` cookies when the default student is first, and
    applies K5 nav + classic font for the observed student.
  - Ported `javascript_csp` enforcement (`page/csp.rs`, `page/shell.rs`,
    `page/context.rs`, `page/layout.rs`).
  - Ported `404 page format` and `exception page for format text`
    (`page/error_pages.rs`, `page/mod.rs`, `page/layout.rs`).
- `693fe0fbab7` `page: in-context 500s, 406 text/locale, locale sort`
  - Ported in-context HTML 500 pages (`page/error_pages.rs`: removed
    `"500 page in a context"`, loads Course/Account/Group/User context layout
    and `js_env`, clears crumbs, keeps `full-width` first); `406`/`400`
    `text/plain` + non-English i18n; `AUT` `text/plain`; strips
    `content-security-policy` on halted 401; non-XHR `redirect_to_login`.
  - Ported `Accept-Language` repeated ranges in `page/locale.rs` using
    `canvas_core::ruby_sort::sort_by_int` (0 Fallbacks left in `page/locale.rs`).
  - Added `ActionController::BadRequest` 400 + `ErrorReport` in `after_write.rs`,
    `text/plain` `Mime::Type` in `api/error_report.rs`, `site_admin`/`default`
    resolution in `api/find.rs`, `page::serve_error_page` in `page/feed_problem.rs`,
    and `prefix:param` matching in `route_actions.rs`.
- `4be1e4629e0` `accounts/sis/plugins: port 3 unregistered routes & cleanup`
  - Ported `PATCH/PUT /accounts/:account_id/sub_accounts/:id`
    (`sub_accounts#update`, including `stuck_sis_fields`, quota cache
    invalidation, HTML/JSON errors) and `sub_accounts#show` HTML error pages.
  - Ported `PUT /api/sis/courses/:course_id/disable_post_to_sis`
    (`disable_post_to_sis_api#disable_post_to_sis`, including inherited term
    grading periods).
  - Ported `plugins#index`, `plugins#show`, `plugins#update` (`PATCH/PUT`), and
    `/api/v1/plugins/:id` with the 42-plugin static registry in
    `routes/registration/plugins_registry.rs`, Canvadocs HTML form, and
    `Api::V1::Plugin#plugin_json` symbol `encrypted_settings` `TypeError` parity.
  - Cleaned up `sis_jobs` (`jobs_v1.rs` -> 0 Fallbacks, `progress.rs` 6 missing
    contexts -> `nil_context()`, `sis_api.rs` and `sis_imports.rs` `page past
    i64` + `raised::yaml`) and `accounts` (`notifications.rs` `ParameterMissing`
    + `raised::yaml`, `csp.rs` `raised::yaml`).
- `da36d327639` `page/accounts/feeds/sis: layout assets, feeds, jobs_v2`
  - Ported `Canvas::Cdn::RevvedAssetUrls#path_to_asset` fallback for
    unfingerprinted assets in `page/assets.rs`, `page/env.rs`, `page/layout.rs`,
    and `page/templates/layout.html` (fonts, timezones, locale, translations,
    favicons), custom brand `ic-brand-favicon` and `ic-brand-apple-touch-icon`,
    `deferred_js_bundles` (`*` and `!bundle` negation for head and foot
    bundles), and `rce_auto_save_max_age_ms` via `ruby_to_i`.
  - Fixed `accounts#sis_import` (`site_admin` access + link, sub-account
    redirect to `/accounts/:id/settings` HTML & JSON with `frame-ancestors`).
  - Ported feed 401/404 refusals and bogus codes (`public_feeds_w16.rs`,
    `feeds.rs`: `topic_entries` 401 `text/plain`, `forums` deleted enrollment
    empty feed, `courses` deleted enrollment parity, bogus codes ->
    `Problem::InvalidCode`).
  - Cleaned up `jobs_v2.rs` (`page past i64`, `non-numeric shard_id`, invalid
    bucket `UncaughtThrowError`, `manage` empty args `ArgumentError`,
    `ActionController::BadRequest`) and fixed `route_path_parameters` in
    `api/error_report.rs` to strip `(.:format)` and bind `prefix:param`
    segments (`by_:group`).

## Gates

- **Write safety** (`python3 rust/scripts/write-safety/check.py`): `0 fallback(s) after a write` on every batch.
- **Gate 1** (slot 17, both servers, HTTP + full DB row diff, unauthorized & logged-out):
  - `w21_shell`: 15/15 identical (all Rust)
  - `w21_csp`: 7/7 identical (all Rust)
  - `w21_routes`: 53/53 identical (51 Rust, 2 expected proxy: missing topic 404 & courses deleted enrollment with assignments)
  - `w21_sis`: 18/18 identical (all Rust)
  - `w21_layout`: 4/4 identical (all Rust)
  - `reports`: 53/53 identical (all Rust, including all 4 in-context 500s & 6 orphan progress cases)
  - `api`: 39/39 identical (all Rust); `shell`: 25/25 (0 regressions)
- **Gate 2** (slot 17, `both-modes.sh --only "rust external"` — 14 spec files, 0 Rust-only failures):
  - Batch 1: `spec/selenium/dashboard_observer_spec.rb` (22 examples, 0 failures, 0 proxied hits)
  - Batch 2: `plugins_controller_spec.rb` (9/8 fail both), `sub_accounts_controller_spec.rb` (20/20 fail both), `disable_post_to_sis_api_controller_spec.rb` (5/5 fail both), `jobs_v1_api_spec.rb` (6/0 both), `jobs_v2_api_spec.rb` (60/6 fail 7 pending both), `progress_api_spec.rb` (3/0 both), `sis_api_spec.rb` (13/0 both), `sis_imports_api_spec.rb` (46/1 fail both), `sis_import_errors_api_spec.rb` (2/0 both)
  - Batch 3: `jobs_v2_api_spec.rb` (60/6 fail 7 pending both), `spec/integration/application_spec.rb` (25/8 fail both), `spec/selenium/admin/account_admin_sis_imports_spec.rb` (2/0 both), `spec/selenium/authorization/application_spec.rb` (2/0 both)
- **Gate 4** (negative control via `rust/scripts/gate4.sh` on slot 17):
  - Mutation dropping `manage_assignments_edit` check in `disable_post_to_sis_action` failed Gate 1 `w21_routes` (52/53: `disable_post_to_sis unauth student` status `401 vs 204`, `content-type: 'text/html' vs None`, `assignments` rows 1 & 2 `post_to_sis='t'/'f'`). Reverted cleanly.

## Left, and why

- **Out-of-area items from the wave 21 brief / cp20-proxied:**
  - LDAP config (`test_ldap_*`, `auth_providers_page.rs`, `ldap_wire.rs`) and
    `session state` (`flash[:delegated_message]` on `/login`): owned by `auth-jwt` (slot 1).
  - `/error_reports` (`routes/chrome.rs`): owned by `rubrics-misc`.
  - `page without a login` (4 cp20-proxied hits): handlers in `assignments`,
    `quizzes`, and `pages` calling `Shell::load` instead of `Shell::load_anonymous`.
  - `non-HTML format` (2 cp20-proxied hits): `submissions` `content_zipper_spec`
    routing `.json` through `page::serve`.
  - `page formats times in UTC, Time.zone isn't` (2 cp20-proxied hits): fixed in
    `modules` (`9e51eab6955`).
  - `course state or root` (1 cp20-proxied hit): course under second root
    account (`users_controller_spec[1:3:3]`), owned by `users`/`courses`.
- **Remaining in-area `Fallback(` sites (471 total):**
  - `page/` (152): mostly context-shell / RCE / LTI / K5 / student-view /
    non-root-account brand chains / non-English unlocalized handler guards
    (`page in a locale` depends on each handler setting `req.ctx.localized = true`;
    `tab label in a locale` for custom LTI/unmapped tab labels).
  - `accounts/` (209): multi-shard lookups, `accounts#update` K5 descendant
    `invalidate_inherited_caches` edge case (`w19-time-c` note: Rails
    `K5::EnablementService#unset_font_in_descendent_accounts` saves each affected
    descendant subaccount separately, queueing `invalidate_inherited_caches` for
    those descendants), `accounts#update` horizon/reparenting/services/nav_menu_links,
    `brand_configs`, `admins` cross-account/broadcast paths, `settings_page`
    encrypted Slack key & paginated announcements, `reports_misc`, and
    `sis_import` with existing SIS batches.
  - `registration/` (86): registration/password-reset flows, non-canvadocs
    plugin views/validators (5 sites in `plugins.rs`), and feed entries with
    section/assignment topics, missing author names, or non-Atom formats.
  - `sis_jobs/` (24): multi-shard / account-scoped `jobs_v2` (6), `progress`
    non-account/course contexts (7), `sis_imports` multi-shard/workflow paths
    (9), and `sis_api` (2).
