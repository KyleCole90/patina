# Wave 6: users-accounts (slot 11)

The Gemini run was cut off by an auth error about 3.5h in. Opus (low effort) took over
from its uncommitted leftovers. Start 08:45 UTC, porting stopped 11:15, end 13:25.
Commit queue waits took about 1h40m of that time.

## Commits
- 889f39382c8 (Gemini, earlier): masquerade checks the real user; POST
- 2101e3be644 accounts: port /accounts/:id/settings page. Recovered settings_page.rs,
  settings_data.rs and the accounts_ext_rows.rs additions. Fixed 3 bugs Gemini left:
  quotas in MiB instead of decimal MB, missing RCE env (JWT, RICH_CONTENT_*), and
  non-hash inheritable settings read as unset. Gate 1 now diffs every ENV key.

## Requests moved (gate 3, spec runs on slot 11)
GET /accounts/:id/settings: before 0 rust (route not registered, 220 in traffic);
after 78 rust / 122 proxy on a HEAD build (8 spec files plus gate 1).
Top fallbacks: root account setting 63, site_admin impact settings 29,
non-empty announcements 14, root locale/time zone/services 6, non-empty alerts 4,
custom_help_links 3.

## Gates (HEAD build 2101e3be644)
1. http_diff (rust/scripts/users-accounts): 34/34 identical, including refused anon (302)
   and student (401) on settings. The settings ENV diff skips CSRF, session and deploy keys.
2. Rust mode, check-suite ids: admin_settings_tab 36/36, sis admin_settings_tab 26/26,
   account_admin_settings 28/28, sub_accounts/settings 8/8, announcements 10/10,
   terms_of_use 9/9, help_dialog 12/12, rcs/alerts 10/11. The alerts failure is
   [1:2:2] on /courses/:id/settings, not this route; it passed 2/2 in each mode
   when rerun alone (flaky). External mode passed the same files earlier this session.
3. See above.
4. Negative control: with quotas in MiB, account_admin_settings :346 and [1:1:2:2], plus
   sub_accounts/settings [1:1:2:2], failed in rust mode. After the fix they pass.

## Discarded leftovers (copies in /scratch/wave6-cancelled/users-accounts)
- POST /accounts/:id (web_update.rs): 4 rust-only failures. Rust writes skip Rails
  cache invalidation and miss the diff-tags setting.
- POST/PUT /images/users/:id (avatar_update.rs): 2 admin_avatars failures.
- /profile/settings: gate 1 shows 5 ENV.PROFILE diffs (sis_user_id without read_sis,
  can_edit_avatar, known_user field types).
- reports_misc attachments: needs canvas_policy::file_facts, which doesn't exist.
- Unverified route and API edits in users.rs, prefs, profile_api, pages, courses_api,
  accounts_api and users_rows.
Not reached: theme editor, page views.

Shared-code commits: none.
