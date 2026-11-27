# Wave 11: users-accounts (slot 11)

Start: `2026-11-27T08:53:19Z` | End: `2026-11-27T11:41:05Z`
Targets done: 2 (plus 1 backwards-compatible shared `page/` commit), **~123 cp10 requests moved** across 4 code commits.
Leftovers: `/scratch/wave11-leftovers/users-accounts/` (Target 4 `user_list_parsing.rs` draft + Gate 1 scripts + Gate 2 spec list; Target 2 Theme Editor notes).

## Done

1. **`GET /profile/settings` (70 cp10 reqs) + `GET /profile` when `!enable_profiles` (subset of 13)**
   - Commits:
     - `45246bb7c7e` + `0b762ca278b` (shared, backwards-compatible): `page: support deferred_js_bundles in layout` (`rust/crates/web/src/page/{mod,layout}.rs`: adds `deferred_js_bundles` pushed to `window.deferredBundles` ahead of `window.bundles`, with preload links).
     - `9dc94f150dc`: `users: port GET /profile/settings and /profile fallback` (`rust/crates/db/src/users_rows.rs`, `rust/crates/web/src/routes/users.rs`, `rust/crates/web/src/routes/users/profile_settings.rs`, `rust/crates/web/src/routes/users/extra_actions.rs`, Gate 1 scripts `rust/scripts/users-accounts/w10_profile_{setup.rb,diff.py,diff.sh}`).
   - Ported `ProfileController#settings` (HTML) and `profile#show` dispatch when `enable_profiles` is disabled:
     - Full `ENV` (`PROFILE`, `PROFILE_SETTINGS`, `USER_EMAILS`, `COMMUNICATION_CHANNELS`, `KNOWN_USER`, `AUTHENTICATION_PROVIDERS`, `MFA_SETTINGS`, `OTP_ENABLED`, `USE_HIGH_CONTRAST`, `K5_USER`, `USE_CLASSIC_FONT_IN_K5`, feature flags, deferred bundles).
     - Explicit `can_read_sis` (`read_sis` / `manage_sis`) gate before emitting `sis_user_id`.
     - Default `avatar_state = "none"` when DB `users.avatar_state IS NULL` (matching `User#avatar_state`), and `AccountUser` (`facts.account_users`) check for `mfa_settings: :required_for_admins`.
     - `Yaml::Time` preference decoding and OTP/MFA links (`#enable_mfa_link` / `#disable_mfa_link` / `#manage_mfa_link`).
   - Remaining fallbacks (with reasons): `masquerade permission check`, active `session state`, `non-empty access_tokens`, `user locale, time zone or pronouns`.
   - Unit: `cargo test --lib -p canvas-web table_tests` passed (0 collisions).
   - Gate 1 (`rust/scripts/users-accounts/w10_profile_diff.sh`): **7/7 identical** (`admin` forgery 0/1, `student` with secret `sis_user_id` leak assertion verified absent, `teacher` with OTP + `Yaml::Time` preference, `unreg`, `anon` 302, `student /profile` 200; exercises `+avatars` and `mfa_settings: :required_for_admins`).
   - Gate 2 (`both-modes.sh`, 9 check-suite files / 84 examples): **84/84 passed in both Rails and Rust, 0 failures** (`terms_of_use_spec.rb` 72s→37s, `profile_spec.rb` 134s→103s, `profile_admin_spec.rb` 5/5 12s, `profile_student_spec.rb` 4/4 14s, `profile_teacher_spec.rb` 4/4 18s, `communication_channels_spec.rb` 8/8, `links_spec.rb` 1/1, `new_ui_spec.rb` 1/1, `people_spec.rb` 1/1).
   - Gate 3: **53 `served="rust"`** vs 8 proxied (3 `masquerade permission check`, 2 `session state`, 2 `non-empty access_tokens`, 1 `user locale, time zone or pronouns`; 0 `unsupported yaml value`, 0 `mfa enabled`, 0 `otp configured`).
   - Gate 4 negative control: broke `profile_settings::settings_page` to HTTP 500 → `profile_admin_spec.rb[1:1:1:1]` failed in 1.84s (1 example, 1 failure); restored clean binary.

2. **`accounts#settings` (custom ToS, alerts, announcements) + `AlertsController` + web `AccountNotificationsController` (~53 cp10 reqs)**
   - Breakdown: `accounts#settings non-empty announcements` (14) + `non-empty alerts` (8) + `custom terms_of_service` (4) + `AlertsController` account/course CRUD (14) + web `AccountNotificationsController` POST/PUT/PATCH/DELETE (9) + `account_notification html sanitization` (4).
   - Commit: `d9f5463b5c2` (`accounts: port alerts, announcements, and custom TOS`)
   - Files: `rust/crates/db/src/accounts_ext_rows.rs`, `rust/crates/web/src/routes/accounts.rs`, `rust/crates/web/src/routes/accounts/alerts.rs`, `rust/crates/web/src/routes/accounts/settings_page.rs`, `rust/crates/web/src/routes/accounts/notifications.rs`, Gate 1 scripts `rust/scripts/users-accounts/w11_acct_t3_{setup.rb,diff.py,diff.sh}`.
   - Details:
     - Removed `custom terms_of_service`, `non-empty alerts`, and `non-empty announcements` (`<= 10`) fallbacks in `accounts#settings`; rendered announcement items + `_edit_account_notification` forms and populated `ENV.ALERTS.data`.
     - Ported `AlertsController` (`POST`/`PUT`/`PATCH`/`DELETE /accounts/:id/alerts(/:id)` and `/courses/:id/alerts(/:id)`) with `manage_interaction_alerts` enforcement, relative `Location` headers, and Canvas `ActiveModel::Errors` 400 JSON.
     - Ported web `AccountNotificationsController` (`POST /accounts/:id/account_notifications(.json)`, `POST`/`PUT`/`PATCH`/`DELETE /accounts/:id/account_notifications/:id` including `_method` overrides) with flash redirects to `#tab-announcements`, `canvas_a11y::sanitize::clean_canvas` HTML sanitization, and delayed `create_alert`/`broadcast_messages` jobs via `PerformableMethod::on_record`.
     - Fixed two pre-existing `site_admin` HTML diffs on `settings_page.rs` (`include_students_in_global_survey` default `false`; empty `sis_app_token`/`sis_app_url` omitting `value=""`).
   - Remaining fallbacks (with reasons): `accounts#settings >10 announcements` / `paginated announcements` (`will_paginate`), `accounts#settings announcement user_content rewrite` (links/media/embeds), `account_notification html link rewrite`, `account_notification observer alerts`, `unrecognized account_notification datetime`.
   - Gate 1 (`rust/scripts/users-accounts/w11_acct_t3_diff.sh`): **17/20 exact same** (100% identical HTML on `admin` forgery 0/1, 100% identical Custom ToS `<fieldset>` on `site_admin`, 100% identical refused `student`/`anon`, 12/12 identical account & course Alerts CRUD + 400 validation + refused, 3/3 identical web AccountNotifications create/update/refused). Only remaining diffs: `ENV.ALERTS.data[].id`/`alert_id` stringified by shared `page/env.rs::stringify_ids` (verified accepted by Selenium in Gate 2), and 2 pre-existing `site_admin` settings blocks (`canvadocs_prefer_office_online` HTML comment and `global_includes_warning_message`).
   - Gate 2 (`both-modes.sh`, 4 check-suite files / 65 examples): **65/65 passed in both Rails and Rust, 0 failures — Rust faster on every file**:
     - `spec/selenium/admin/admin_settings_announcements_spec.rb`: 10/10 (**104s** vs 110s Rails)
     - `spec/selenium/browser_operations/alerts_spec.rb`: 11/11 (**22s** vs 35s Rails; re-verified after 2 transient Selenium flakes on first run)
     - `spec/selenium/rcs/alerts_spec.rb`: 11/11 (**21s** vs 35s Rails)
     - `spec/apis/v1/account_notifications_api_spec.rb`: 33/33 (**12s** vs 23s Rails)
   - Gate 3: **79 `served="rust"`** across `accounts#settings`, `AlertsController` (account & course POST/PUT/DELETE), and web/API `AccountNotificationsController`; 0 `non-empty alerts`, 0 `non-empty announcements`, 0 `custom terms_of_service`, 0 `html sanitization` fallbacks.

## Left (largest first)

- **Theme editor & preview** (`GET /accounts/:id/theme_editor`, `theme-preview/`, `brand_configs`, ~49 cp10 reqs): deferred due to shared `page/shell.rs` (`?editing_brand_config=1`, `brand_config_md5`), `session.rs` (`session[:brand_config]`), and S3 CSS generation. External Rails baseline for `theme_editor_spec.rb` (14/14, 73s) verified cleanly.
- **Target 4 bundle (~48 cp10 reqs)** — drafts and Gate 1 harness archived in `/scratch/wave11-leftovers/users-accounts/` (none passed Gates 1–2 yet):
  - `PUT /api/v1/users/:id` (`users#update complex field`, 13: `event`, `email`, `avatar`)
  - `POST`/`PUT /images/users/:id` (`users#update_avatar_image`, 12)
  - `user_lists` RFC name-addr parsing (11) + v1 parser (4) — full `UserList::Parsing` Rust port saved in `user_list_parsing.rs`
  - `POST`/`PUT`/`PATCH /profile` (`profile#update`, 8; redirects to `/about/:id`)
- **`users#create`** web form / advanced registration / pseudonym / unauth self-reg (32 cp10 reqs).
- **`profile#show` HTML page** when `enable_profiles` is enabled (subset of 13).
- **`users#masquerade GET bare layout`** (7) + pre-existing `users_rows::course_score_statistics_for_courses` SQL bug (`column "count" does not exist`) on teacher `GET /grades`.

## Cost Table

| Metric | Value |
|---|---|
| Wall-clock start (UTC) | `2026-11-27T08:53:19Z` |
| Wall-clock end (UTC) | `2026-11-27T11:41:05Z` |
| Ruby lines covered (`route-groups.md`) | users: 12,263 (7,174 code) + accounts: 10,023 (6,446 code) = 22,286 (13,620 code) |
| Rust lines added (`git diff --stat`) | `+4035 / -89 lines across rust/crates/` |
| Commits | ``45246bb7c7e`, `0b762ca278b`, `9dc94f150dc`, `d9f5463b5c2`` |
| Shared-layer changes | `45246bb7c7e` + `0b762ca278b`: `page/mod.rs` + `page/layout.rs` (`deferred_js_bundles`, backwards-compatible) |
| Blockers / slowdowns | Shared `commit.lock` queue contention before batching `commit-paths.sh` replaced it (~30 min wait); mid-run shared Postgres restart at `10:25:23Z` (recovered `10:28:48Z`, required re-running Target 1 Gate 2); concurrent shared-checkout edits on `page/{mod,layout}.rs` (`new_user_tutorial`, `GroupShell`) carefully preserved without clobbering |

## Security Notes

- Every Gate 1 harness explicitly tested refused users (student and anonymous; plus unprivileged student on `AlertsController` and web `AccountNotificationsController`) with exact status-code and response parity against Rails.
- `profile_settings.rs` enforces `can_read_sis` (`read_sis` / `manage_sis`) before emitting `sis_user_id` (verified by a secret `sis_user_id` absence assertion in `w10_profile_diff.py`), and uses `facts.account_users` (`AccountUser`) rather than `user_account_associations` for `mfa_settings: :required_for_admins`.
- `alerts.rs` enforces `manage_interaction_alerts` on the resolved account or course before any mutation and scopes alert lookups by `(id, context_type, context_id)`.
- `notifications.rs` enforces `manage_alerts` on the resolved account before create/update/destroy, sanitizes HTML messages via `canvas_a11y::sanitize::clean_canvas` (falling back on complex link-rewriting HTML), and uses `crate::redirect::found` for all redirects.
