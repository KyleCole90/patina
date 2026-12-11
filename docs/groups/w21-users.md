# Wave 21 — `users` Area Report

Area scope: `rust/crates/web/src/routes/users*`, `rust/crates/web/src/routes/dashboard*`, `rust/crates/web/src/routes/gated.rs` (`career_experience`), and backing DB queries in `rust/crates/db/src/{users_rows,fuc_tail3_rows}.rs`.

## Landed Commits (`rust-port`)

1. **`bb21883cf95`** — `users: cp20 proxied fixes, users#show, avatar cookies`
   - Cleared all 3 `cp20-proxied` hits (`profile#update` non-XHR HTML form submissions x2, `users#show` enrollment visibility x1).
   - Fixed `/images/users/:id` cookie parity (`w20-avatar` 9/15 -> 15/15) and added `profile_api::sync_fresh_session` for logged-in non-API web routes arriving without a session cookie.
   - Ported all remaining `w20-users.md` `users#show` items (merged/deleted users, sub-account admin `current_context`, enrollment visibility) and added the `rust/scripts/users-w21/` Gate 1 harness.
2. **`c687089575c`** — `users, dashboard: port 6 routes and clear 211 fallbacks`
   - Registered and ported the 6 remaining `rust_registered=no` routes in the area:
     - `GET /oauth_success` (`users#oauth_success`)
     - `POST /users/:user_id/messages` (`messages#create`)
     - `GET /api/v1/career/experience_summary` (`career_experience#experience_summary`)
     - `POST /api/v1/career/switch_experience` (`career_experience#switch_experience`)
     - `POST /career/switch_experience` (`career_experience#switch_experience`)
     - `POST /api/v1/career/switch_role` (`career_experience#switch_role`)
     - *(The other 7 originally-unregistered routes in the brief landed concurrently via other area owners: `POST /api/v1/users/:user_id/content_shares/:id/add_users` in `60b082611c9` (`migrations`), and the 6 `career#show` routes in `dcf4e510039` (`rubrics-misc`).)*
   - Cleared **211** `Fallback(` sites across `users*` and `dashboard*`:
     - `users/prefs.rs`: WCAG high-contrast color defaults, `mobile_settings`, preference validation.
     - `users/notifications.rs`: missing/invalid param error parity, default notification frequencies, `comm_update` validation.
     - `users/model_json.rs`: timestamps, storage quota, IANA `time_zone` resolution.
     - `users/fuc_tail3.rs` & `db/fuc_tail3_rows.rs`: HTML `update_profile`, profile links/services, pronunciation role checks.
     - `users/w16_routes.rs` & `users/w16_b2.rs`: `toggle_disable_inbox`, `admin_split` (`merge_data` + avatar), fresh-session cookie sync.
     - `users/pages.rs`, `users/profile_settings.rs`, `users/show_page.rs`: `Shell::load_k5` / `load_k5_nicknames`, `render_profile_pronouns_select`, `profile_show_other` layout wrapper, `user_time_zone`/`user_locale`/`</form>` HTML parity, `GET /register` anonymous session cookie cleanup, `course_admin_permissions` subset check (`show_page.rs` down to 2 Fallbacks).
     - `users/profile_api.rs`, `users/profile_update.rs`, `users/extra_actions.rs`, `users/confirmations.rs`, `users/custom_data.rs`: `users#update` validations (255-char `name`/`short_name`, blank name, unavailable locale, `banned_email_domains`, 100-channel limit, non-scalar/non-hash params), `account_users` sort/search 400s, `grades_for_student` `restrict_quantitative_data` + account-chain default grading standard, `password_session_redirect_call` remember-me redirect, `re_send` JSON/HTML/custom-from parity, `custom_data` yaml/jsonb handling.
     - `users/merge.rs`, `users/create.rs`, `users/observers.rs`: strong-params non-scalar drops, Unicode `unique_id`, `observers` `uuid`+`lti_id` includes, `observees` `NameError` parity & `>255` unique_id 422.
     - `dashboard/{cards,activity,page_views,planner}.rs`: `dashboard_positions` bogus asset 404, `activity_stream` unknown `context_code`, `ignores` nil-method, `planner` `set_user` (`read_as_parent`), `online_meeting_url` (calendar events only), feedback gravatar fallback, invalid base64 bookmarks, `todo_date` validation, career role labels.
   - Added Gate 1 casesets `unreg_w21`, `c1_w21`, `d_w21`, `efg_w21` to `rust/scripts/users-w21/{cases.py,seed.rb}`.

## Before / After Counts

| Metric | Before (`bb21883cf95~1`) | After (`c687089575c`) | Delta |
| --- | ---: | ---: | ---: |
| `Fallback(` in `routes/users*` + `routes/dashboard*` | 503 | 292 | -211 (-41.9%) |
| `Fallback(` incl. `routes/gated.rs` | 506 | 295 | -211 (-41.7%) |
| `cp20-proxied` hits in area | 3 | 0 | -3 |
| Unregistered routes (`rust_registered=no`) in area | 13 | 0 | -13 (6 here + 7 in `60b082611c9`/`dcf4e510039`) |
| `w20-avatar` Gate 1 parity | 9/15 | 15/15 | +6 |

## Verification Gates

- **Write safety (`rust/scripts/write-safety/check.py`)**: 0 fallback-after-write sites in any area file.
- **Route table & GraphQL introspection (`cargo test -p canvas-web --lib -- table_tests introspection::tests`)**: 3/3 passed on `e5894b473c4`.
- **Gate 1 (`rust/scripts/users-w21/run.sh`, HTTP + full `public` DB diff)**:
  - `prof_upd`: 17/17 identical (all Rust)
  - `show_w21`: 12/12 identical
  - `c1_w21`: 28/28 identical
  - `d_w21`: 15/15 identical (all Rust)
  - `efg_w21`: 25/25 identical (all Rust)
  - `unreg_w21`: 23/23 identical (note: 2 `content_shares#add_users` cases can vary on Postgres heap order for `receivers` because Rails has no `ORDER BY`)
  - `w20-avatar`: 15/15 identical; `w20-showx` 13/13, `w20-dash` 16/16, `w20-grades` 16/16, `w20-career` 12/12.
- **Gate 2 (RSpec `rust` vs `external` baseline on slot 10)**:
  - Full 19-spec sweep (688 examples) after Commit 1: **0 Rust-only failures**.
  - Final targeted sweep on `c687089575c` binary across 8 runnable spec files (`integration/profile_spec.rb`, `integration/users_controller_spec.rb`, `apis/v1/users_api_spec.rb`, `apis/v1/user_observees_api_spec.rb`, `apis/v1/content_share_spec.rb`, `selenium/profile/profile_spec.rb`, `selenium/dashboard/dashboard_spec.rb`, `selenium/dashboard/planner/student_planner_spec.rb` — 543 examples): **0 Rust-only failures**.
- **Gate 4 (negative control)**: mutating `profile_update` flash notice `"Settings successfully updated"` -> `"Settings MUTATED updated"` was caught by `prof_upd` (`MUTANT_EXIT=1`).

## What Is Left (292 `Fallback(` in `users*` + `dashboard*`, 3 in `gated.rs`)

Per-file remaining `Fallback(` counts on `c687089575c`:
- `dashboard.rs` (1), `dashboard/activity.rs` (31), `dashboard/cards.rs` (4), `dashboard/page_views.rs` (52), `dashboard/planner.rs` (15)
- `users.rs` (6), `users/confirmations.rs` (8), `users/create.rs` (21), `users/custom_data.rs` (4), `users/extra_actions.rs` (6), `users/fuc_tail.rs` (6), `users/merge.rs` (17), `users/observers.rs` (24), `users/pages.rs` (16), `users/prefs.rs` (1), `users/profile_api.rs` (40), `users/profile_settings.rs` (17), `users/profile_update.rs` (9), `users/show_page.rs` (2), `users/user_list_v1.rs` (7), `users/w16_b2.rs` (2), `users/w16_routes.rs` (3)
- `gated.rs` (3)

Grouped by external owner / reason:
1. **External HTTP services / plugins (external owners)**:
   - **PV4 page views service** (`dashboard/activity.rs:2123`, `users/custom_data.rs:487`, `users/show_page.rs:618`) — needs PV4 client.
   - **Kaltura media client** (`users/extra_actions.rs:310`) — external Kaltura HTTP API.
   - **Diigo / bookmark search external HTTP** (`users/w16_b2.rs:179`, `users/w16_routes.rs:225`) — external HTTP service.
   - **Google Drive OAuth plugin** (`users/fuc_tail.rs:122,126,166`) — external OAuth token exchange & plugin config.
   - **LDAP / SAML authentication & registration** (`users/profile_update.rs:589`, `users/observers.rs:658,661`) — owned by `auth-jwt` / external auth providers.
   - **reCAPTCHA verification / rendering** (`users/create.rs:276`, `users/pages.rs:1036`) — external reCAPTCHA integration.
   - **Athena learning agent & Widget Dashboard / Brand Config** (`dashboard/page_views.rs:237,1077,1806`) — feature-gated UI / brand config owned by `accounts-shell`.
2. **Multi-shard Switchman operations** (`dashboard/activity.rs:278`, `dashboard/page_views.rs:2253,2731`, `users/merge.rs:71,222`, `users/user_list_v1.rs:147`): cross-shard user merges, splits, stream items, K5 aggregation, and sharded duplicate detection.
3. **Shared serializer / i18n / Rails-quirk / SQL-ordering guards**:
   - Non-English locale templates, ICU sort keys, and `i18n::resolve` misses (`dashboard/activity.rs:1791,1855`, `dashboard/page_views.rs:644,724,852`, `users/confirmations.rs:147`, `users/profile_api.rs:2500,2534`, `users/profile_settings.rs:137,382,2454,2456`).
   - Queries without `ORDER BY` where multi-row tie order depends on Postgres heap/Rails load order (`dashboard/page_views.rs:226,3148`, `users/profile_settings.rs:166`).
   - Complex Rails-only sub-features: `users/profile_api.rs` custom `avatar_external_url_patterns` / SIS stickiness / non-trivial email validator; `users/create.rs` & `users/observers.rs` pairing/registration edge cases; `users/merge.rs` fake-student double `error_reports`; `users/prefs.rs` Rails nil-record `RecordInvalid` bug (`set_text_editor_preference`); `dashboard/activity.rs` moderated/temporary-enrollment grading counts, sub-assignments, and unported stream asset types; `dashboard/page_views.rs` K5 calendars and announcement file-link expansion; `dashboard/planner.rs` unported plannable edge cases.
