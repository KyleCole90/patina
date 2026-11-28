# Wave 12: users-accounts (slot 11)

Start `2026-11-27T15:20:43Z`, end `2026-11-28T20:15Z` (pass 3 from 16:45Z). Gate 1 = HTTP parity (`rust/scripts/users-accounts/w12_*`), gate 2 = check-suite spec files (Rails-only vs Rust), gate 3 = `served="rust"` in the Rust log during gate 2. Gate 4: blanking the notification name in `60e6f581afd` failed 8/10 `notifications_spec` examples; reverted.

Commits (cp11 requests moved):
- `cc2eb72722f` avatar `PUT/POST /images/users/:id` (12): g1 9/9; g2 admin_avatars 17, profile 51.
- `db915f16388` `/accounts/:id/statistics` (8): g1 4/4; g2 statistics 8/8.
- `22ef8fd24c6` user_list v2 RFC name-addr parsing (11): g1 7/7; g2 140/140.
- `f595e0678af` account reports with attachments (13): g1 7/7; g2 account_reports_api 21/21.
- `2d980b34731` + `7d3ab19c3e3` manageable_courses verbose dates and `.json` (10): g1 5/5; g2 43/43.
- `60e6f581afd` messages#index (9): g1 3/3; g2 notifications 10/10.
- `ba8a8fe85eb` `POST _method=put` user and settings updates (8): g1 7/7; g2 42/42.
- `4d5ae0ffb2d` account-user sorts, bookmarks, temporary enrollment filters, deleted user show, rename, report avatar, reparent refusals, admins, users#update avatar/event (~49): g1 72/72; g2 users_api 274, accounts_api 194, admins_api 34, admin_tools 39.
- `d265706ed34` `/split/` route (3); `950fb985921` users#update email (4): g1 24/24.
- `e17493b2e7d` profile#show `/profile` and `/about/:id` (13): g1 9/9; g2 89/89.
- `ee5b452cad9` `/register` identity redirect (2); `34a66798257` the anonymous registration form (6): g1 9/9 + 3/3; g2 registration_landing 9, users_spec 15; g3 8 rust.
- `2a7e9eec39c` observees by credentials (7): g1 7/7; g2 user_observees_api 48/48.
- `90dc2088fcd` settings-page announcement times in the root time zone; `6e649c2e0a3` remove account users (5): g1 5/5; g2 36 + 28 + 8.
- `88cf582e897` teacher activity course report (4): g1 3/3.
- `2a6324305bb` `GET /users/:id` (10): g1 10/10; g2 users_spec 15, people_spec 75, temporary_enrollment 5; g3 8 rust, 2 fallback (temporary_enrollments flag, site-admin viewer).
- `a2f44d0ee5d` theme editor (16): g1 4/4; g2 theme_editor_spec 14/14; g3 11 rust, 5 brand-config fallbacks.
- `75b7adef26c` UserList v1 and web `POST /accounts/:id/account_users` (8, plus 4 that create pending users): g1 13/13 with DB rows equal; g2 67/67; g3 19/19 rust.
- `350cb81ee8e` reports_tab (6): g1 4/4; g2 account_admin_settings 29/29; g3 5 rust, 1 report history.
- `a70dc369b94` account users `sort=sis_id`/`integration_id` (1+): g1 23/23; g2 users_api rust fails the same 12 non-check-suite (in-process mock) examples as Rails.
- Pass 3, `85cef787120` users#create, web form and API (~32): teacher, student (join code) and parent (pairing code) self-registration logging the new user in, admin creation (also on site admin), Rails-style validation error JSON, SMS and email channels, auth providers, time zones and locale, `confirmation_url` (the api_show copy now matches Rails' presenter too), `destination` session tokens. g1 34/34 with DB rows equal (fresh setup per side; the login is checked by a follow-up request); g2 users_api (same 12 as Rails), users 15, self_enrollment (same 6 failures as Rails), new_login teacher 5, parent 7, student 5, new_user_search 17, enrollments_api 230 (same 2 as Rails); g3 the selenium creates 28/28 rust, API 14 rust, 1 left (a real SIS reactivation).
- Pass 3, `8a1535ea8fb` UserMerge and SplitUsers (5) for users whose data is logins and channels: merge-data items and records, LTI id swap, positions, associations, recompute and root-account jobs; `sis_user_id:` ids and `destination_account_id`. g1 7/7 with DB rows equal, after the merge alone too; g2 users_api (same 12), users_spec 15; g3 6/6 rust.

Shared-layer changes (all backwards-compatible): `4487948e4db` `policy::load::load_roles`; `296863334c7` re-export `auth::audit_login_registry`; `c64a3024915` page opt-in root/account time zone; `1a68d14b772` `Page.head_before_css` (bare layout `yield :head`, empty by default); `7149b1425a1` re-export `auth::validate_password_policy`; `bb4b85841b8` extract `enrollments::api::self_enroll_student` (no behavior change).

Allowed diffs, normalized in the scripts: Rails skips `CANVAS_COOKIE_CONSENT_STATE`/`Object.assign(ENV, {})` when no js_env ran; the shared crumb escapes `'` as `&#x27;`; `env::stringify_ids`; new ids on fresh-setup write gates; Rails re-sends session cookies on logged-in responses and hands a cookie-less client `_csrf_token`/`log_session_id`; Rails records the proxy's IP as `current_login_ip`, Rust the forwarded-for address (as `/login/canvas` does); a merged-away user's regenerated uuid and lti_id.

Blockers, with reasons:
- `remove_from_root_account` cascade (2): it destroys enrollments, and enrollment destroy with side effects is still a fallback in the enrollments area.
- users#create SIS reactivation of a deleted login (1): it updates the existing user instead of creating one; not ported. Non-English locales (none in the check suite) need a translation catalog.
- Merges of users with enrollments, submissions or other moved data (2 in users_spec's admin merge): UserMerge's enrollment and submission moves depend on enrollment side effects the enrollments area keeps in Rails.
- Accepted earlier: page-auth session work, `Rails.cache`, rows without ORDER BY, pandata, Kaltura, Node SASS (theme preview and brand_configs POST), slot 17's rewriter.

Cost: Ruby lines 22,286 (users + accounts); Rust and scripts +9,882/-485 over passes 1-2 and +2499/-123 in pass 3, about 2,400 of it the two Rails-dumped fixtures (`reports_tab.html`, `theme_editor_schema.json`). Slowed by the cargo-slot build queue (10-minute builds), commit-ref races, and worktree rebases.
