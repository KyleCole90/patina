# Wave 12: users-accounts (slot 11)

Start `2026-11-27T15:20:43Z`. Commits (cp11 requests moved; gate 1 = HTTP parity, gate 2 = check-suite specs, Rails vs Rust):
- `cc2eb72722f` avatar `PUT`/`POST _method=put /images/users/:id` (12 unregistered + stub): g1 9/9; g2 admin_avatars 17/17, profile 51/51 both modes; g3 10 rust.
- `db915f16388` `GET /accounts/:id/statistics` (8): g1 4/4; g2 account_admin_statistics 6/6 + sub_accounts/statistics 2/2; g3 28 rust, 0 fallback.
- `22ef8fd24c6` `user_lists` RFC name-addr parsing (11): g1 7/7; g2 people_settings, add_people, people, new_enrollment_ui, account_admin_settings, sub settings 140/140.
- `f595e0678af` account reports with attachments (11+2): g1 7/7; g2 account_reports_api 21/21; run_time keeps microseconds now.
- `2d980b34731` + `7d3ab19c3e3` manageable_courses verbose dates (8) + `.json` route (2): g1 5/5 (UTC + Denver); g2 content_migrations 20/20, new_content_migrations 18/18, cross_listing 5/5.
- `60e6f581afd` messages#index list (9): g1 3/3; g2 notifications 10/10; **g4**: blanking Notification Name failed 8/10 notifications examples, reverted.
- `ba8a8fe85eb` `POST _method=put` to `/api/v1/users/:id` and `/settings` (4+4): g1 7/7; g2 courses, navigation, oauth, terms_of_use 42/42.
- `4487948e4db` (shared, backwards-compatible) `canvas_policy::load::load_roles`.
- `4d5ae0ffb2d` account users sorts/bookmarks/temporary enrollment filters/short search term (17), deleted user show (4), rename sortable_name (2), report_avatar_image (3), parent_account_id refusals (6 of 7), admins with unheld roles (5), users#update avatar + event (9 of 13), profile_pics require_registered_user: g1 72/72 across 8 scripts; g2 users_api 274, accounts_api 194, admins_api 34, admin_tools 39, profile 51, admin_avatars 17.
- `d265706ed34` `POST /api/v1/users/:id/split/` (3): users_api 274/274.
- `e17493b2e7d` profile#show `/profile` and `/about/:id` (13): g1 9/9; g2 profile 51, profile_admin 5, teacher 4, student 4, rcs/eportfolios 16, terms_of_use 9 (89/89); also profile pics folder creation touches the user (Folder#touch_context).
- `ee5b452cad9` `/register` identity redirect (2): g1 9/9; g2 registration_landing 8/8, people/users 15/15.
- users#update email (4): g1 24/24; g2 users_api 274/274.

Allowed diffs (normalized in the scripts): layout always emits `CANVAS_COOKIE_CONSENT_STATE`/`Object.assign(ENV, {})` (Rails omits them when the action never called js_env); shared crumb renderer escapes `'` as `&#x27;`; shared `env::stringify_ids` stringifies `known_user.id`; `run_time` of unfinished reports; id-ordered profile links (Rails has no ORDER BY).

Left, with reasons:
- Blocked on page-auth (slot 16): `users#new` registration page (6) and `users#create` web/self-registration (33) need the anonymous page shell and session login; masquerade bare layout (7); `redirect_to_previous` updates (4, session `require_terms`); observees by credentials (7, `audit_login_registry` is private to auth/login.rs).
- Nondeterministic in Rails: avatar/report saves for users without a name (name comes from `Rails.cache`'d email); profile avatar block (`Rails.cache` + unreadable `session["reported_<id>"]`); several common contexts (no ORDER BY).
- External: pandata token (DynamicSettings secrets), media_download (Kaltura).
- Depends on slot 17 user-content rewriter: `account_notification html link rewrite` (3).
- Not ported yet (portable, large): GET `/users/:id` (10: show page, 5 partials, time zone list), theme editor/preview/brand_configs (~49; also needs page-shell `editing_brand_config` and session `brand_config`), UserList v1 + `POST /accounts/:id/account_users` (8, with AccountUser notifications), reports_tab (6, 35 plugin partials), UserMerge/SplitUsers and remove_from_root_account cascades (7), `include_deleted_users` search (1), and the other one-request reasons in `/scratch/wave12-leftovers/users-accounts/LOG.md`.

Cost: Ruby lines 22,286 (users + accounts); Rust ~+4,100/-330 over the commits above; shared-layer change `4487948e4db`; slowed by a 16-build memory squeeze (cargo-slot limiter), commit-ref races, and two worktree rebases for stale-base conflicts.
