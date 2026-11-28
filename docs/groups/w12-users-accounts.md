# Wave 12: users-accounts (slot 11)

Start `2026-11-27T15:20:43Z`, end `2026-11-28T16:30Z`. Gate 1 = HTTP parity (`rust/scripts/users-accounts/w12_*`), gate 2 = check-suite spec files (Rails-only vs Rust), gate 3 = `served="rust"` in the Rust log during gate 2. Gate 4: blanking the notification name in `60e6f581afd` failed 8/10 `notifications_spec` examples; reverted.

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

Shared-layer changes (all backwards-compatible): `4487948e4db` `policy::load::load_roles`; `296863334c7` re-export `auth::audit_login_registry`; `c64a3024915` page opt-in root/account time zone; `1a68d14b772` `Page.head_before_css` (bare layout `yield :head`, empty by default).

Allowed diffs, normalized in the scripts: Rails skips `CANVAS_COOKIE_CONSENT_STATE`/`Object.assign(ENV, {})` when no js_env ran; the shared crumb escapes `'` as `&#x27;`; `env::stringify_ids`; new ids on fresh-setup write gates; Rails re-sends session cookies on the logged-in `/register` 302.

Blockers, with reasons:
- `remove_from_root_account` cascade (2): it destroys enrollments, and enrollment destroy with side effects is still a fallback in the enrollments area.
- users#create self-registration and web form (~33): new-user session login, `destination` session tokens, validation error JSON, notifications; the password cases also need time zone/locale, `confirmation_url` and auth providers. Portable, not ported.
- UserMerge (3) and SplitUsers (2): portable for data-light users, but about 1,000 Rails lines of merge-data items that split replays. Not ported.
- Accepted earlier: page-auth session work, `Rails.cache`, rows without ORDER BY, pandata, Kaltura, Node SASS (theme preview and brand_configs POST), slot 17's rewriter.

Cost: Ruby lines 22,286 (users + accounts); Rust and scripts +9,882/-485 over the commits above, about 2,400 of it the two Rails-dumped fixtures (`reports_tab.html`, `theme_editor_schema.json`). Slowed by the cargo-slot build queue (10-minute builds), commit-ref races, and worktree rebases.
