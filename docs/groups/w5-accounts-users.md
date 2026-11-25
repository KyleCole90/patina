# Wave 5: accounts-users (slot 13)

Gemini hit a quota error 2h20m in, nothing committed. Opus took over 22:01 UTC,
verified or discarded the leftovers; porting stopped 00:00, report ~00:50 UTC.
## Requests moved (GET, Gate 3, slot-13 Rust log; cp4 before = 0, unregistered or fallback)
| Target | Gate 3 after (rust / proxied) |
|---|---|
| `/api/v1/users/:id/colors/` (588) | 107/0 (calendar2_agenda) |
| `/accounts/:id/authentication_providers` (98) | 89/0 |
| `/login/canvas` + forgot-password/register (94+) | 16/1 |
| `/login/oauth2/confirm` (17) | 8/4 |
| `/accounts/:id/users` (23), `/permissions` (17), `/sub_accounts` (9), `/accounts/:id/` (16) | 15/2, 16/1, 9/0, 1/0 |
| `/accounts/:id/avatars` (31) | 1/60 (mostly fallback) |
## Gates (final binary = HEAD 1e092fdfa31 + these commits)
1. `rust/scripts/accounts-users/run.sh`: 39 requests, Rails and Rust match on
   all 39. That includes 12 refused-user requests: anonymous, student, teacher, a
   sub-account on the auth providers page, the oauth2 confirm and accept CSRF
   checks, and permissions, sub_accounts and avatars. One check is marked FAIL
   because the script expects 302, but both servers return 401 (`POST /accounts/:id` as a student is proxied).
2. Each file was run in both modes before its commit and matched: auth providers
   34+10, login/logout 11, sign_in 11, forgot 8, registration 9+5, terms 9,
   apis/auth 59, oauth 11, theme_editor 14, avatars 18, user search 17,
   permissions 17, sub_accounts 7, course search 15, temp enrollment 5,
   calendar settings 20, calendar2_agenda 26. Failures that are not from this work:
   - login_logout:105 fails in both modes.
   - apis/auth_spec has the same 22 failures in both modes.
   - admin_avatars [1:2:3] fails in Rust mode only. It already failed in the cp4 Rust run, and the page in that example is proxied.
   Final-binary rerun: account_admin_auth_providers :315 failed once while a parallel build was loading the machine, then passed 3 of 3 times in both modes. calendar2_agenda :159 had one Selenium URI flake and passed on rerun.
3. See the table above.
4. `web_index` stubbed to "broken" (throwaway worktree): auth providers spec 34/34 fail.

Fixed: the auth providers page redirected refused users to `/` and checked login
before the sub-account check; now Rails order, refused/anon users fall back (401).
Discarded as unverified (saved in /scratch/w13-unverified): courses API
`accessibility_course_statistic`, manageable_courses search/`.json`, `split/`,
unwired `web_update.rs` (`POST /accounts/:id`, 71) and `avatar_update.rs`.
Not reached: `/accounts/:id/settings` (220), `/profile/settings` (70), theme
editor, page views, locale and browser_locale fallbacks.

Shared code: none. Commits: 1a72aa43620 colors/, 19260e6854c auth, accounts pages, report.
