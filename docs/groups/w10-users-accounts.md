# Wave 10: users-accounts (slot 11)

Start: `2026-11-26T19:35:38Z` (work window ~2h25m, plus commit-lock queue drain).
Targets done: 5 (plus 1 shared 1-line template fix), **206 cp9 requests moved** across 6 commits.
Leftovers: `/scratch/wave10-leftovers/users-accounts/` (`profile_settings.rs` draft + Gate 1 scripts for `GET /profile/settings`). Shared working tree is clean of our edits.

## Done

1. **Unregistered `POST`/`PUT`/`PATCH /accounts/:id`** (`accounts#update`, 73 cp9 reqs: 71 POST + 2 PUT)
   - Commit: `d7e3358d1b4` (`accounts: port POST/PUT /accounts/:id web and JSON update`)
   - Ported `AccountsController#update` (HTML form & JSON) in `rust/crates/web/src/routes/accounts/web_update.rs`, `accounts.rs`, and `accounts_rows.rs`: strong params, `stuck_sis_fields` CSV stickiness, quotas, time zones (including Latin America), IP filters, help links validation, number separators validation, K5 enablement, default dashboard view, course template assignment, `TermsOfService` / `TermsOfServiceContent`, and empty `nav_menu_links` (`[]` with no existing links) no-op.
   - Gate 1 (`rust/scripts/users-accounts/w10_update_diff.sh`): **16/16 identical** (10 HTML updates, 2 JSON updates incl. validation errors, 4 refused anon/student HTML & JSON).
   - Gate 2 (`both-modes.sh --only "external rust"`, 8 files / 65 check-suite ids): **65/65 identical** (64 pass in both modes; `admin_settings_tab_spec.rb:377` fails identically in both modes). Rust faster on every multi-spec file (`54s->43s`, `135s->114s`, `125s->104s`).
   - Gate 3: **108 `served="rust"`**, 0 `nav_menu_links` fallbacks (4 proxies: 2 `slack_api_key encryption`, 1 unauthorized HTML, 1 unauthenticated HTML).

2. **`accounts#settings site_admin impact settings`** (51 cp9 reqs)
   - Commit: `d821e8cc34d` (`accounts: render site_admin impact settings section`)
   - Removed the `site_admin` fallback in `rust/crates/web/src/routes/accounts/settings_page.rs`, rendered the `<fieldset><legend>Impact settings</legend>` section for root and sub-accounts, and fixed two pre-existing sub-account diffs revealed by full HTML diff (`sis_source_id` omitting `value=""` when nil; `"Account Surveys "` label).
   - Gate 1 (`rust/scripts/users-accounts/w10_impact_diff.sh`): **7/7 identical** (root default, root consortium, sub default, sub impact as site_admin, plus root_admin 200, refused student 401, anon 302).
   - Gate 2 (4 files / 30 check-suite ids): **30/30 pass in both modes** (`sis/admin_settings_tab_spec.rb` `167s->143s`).
   - Gate 3: **29 `served="rust"`**, **0 `site_admin impact settings` fallbacks**.

3. **`update_api specialized settings service` (34) + `show_settings password_policy` (2)** (36 cp9 reqs)
   - Commit: `e7bf9b58a0d` (`accounts: port password_policy, ms_sync, k5 in update_api`)
   - Ported `password_policy` validation/storage & `show_settings` merging, `K5::EnablementService`, `default_dashboard_view`, `MicrosoftSync::SettingsValidator` (exact error messages and empty-string normalization), and CSV `stuck_sis_fields` parsing in `rust/crates/web/src/routes/accounts/accounts_api.rs`. Kept fallbacks for `horizon_account` delayed jobs and truthy `force_default_dashboard_view`.
   - Gate 1 (`rust/scripts/users-accounts/w10_update_api_diff.sh`): **15/15 identical** (incl. refused student 403 and anon 401).
   - Gate 2 (2 files / 35 check-suite ids: 33 `accounts_api_spec.rb` + 2 `account_admin_settings_spec.rb`): **35/35 identical** (34 pass; `accounts_api_spec.rb:1305` in-process RSpec mock fails identically in both modes; `accounts_api_spec.rb` `365s->24s`).
   - Gate 3: **80 `served="rust"`**, **0 fallbacks**.

4. **`grades with grading periods`** (32 cp9 reqs)
   - Commits:
     - `bbfde45d9c6` (shared, backwards-compatible): `avoid rendering None for empty crumb URL in nav_header` (`rust/crates/web/src/page/templates/nav_header.html`: `{{ crumbs[0].url or '' }}`).
     - `bc6b28e315e`: `users: support grading periods on GET /grades page` (`rust/crates/web/src/routes/users/pages.rs`: loads active course/term grading periods via `grading_config_rows`, computes current/requested period, fetches per-period score, respects `display_totals_for_all_grading_periods` & grader rights, renders `_grading_periods_selector.html.erb`).
   - Gate 1 (`rust/scripts/users-accounts/w10_grades_diff.sh`): **5/5 identical** (default `/grades`, specific period, period `0`, refused other user 401, anon 302).
   - Gate 2 (2 files / 33 check-suite ids): `weights_on_global_grades_spec.rb` **23/23 pass in both modes** (`437s->93s`); `global_grades_spec.rb` 9/10 pass in rust (1 failure on `:207` is an unrelated panic in `routes/submissions/reads.rs` for `manage_admin_users` after navigating from `/grades` to gradebook).
   - Gate 3: **26 `served="rust"`**, **0 `grades with grading periods` fallbacks**. Note: teacher `/grades` still hits a pre-existing DB error (`column "count" does not exist` in `users_rows::course_score_statistics_for_courses`).

5. **`POST /courses/:id/user_lists.json` & `/accounts/:id/user_lists.json` `"database error"`** (14 cp9 reqs)
   - Commit: `6867ff41772` (`users: fix user_lists trusted_account_ids lookup`)
   - Replaced broken `db::account_trusted_ids` (which queried non-existent `public.account_associations`) with `Account#trusted_account_ids` (`site_admin` when caller has an active `site_admin` pseudonym), fixed root account `root_account_id = 0` handling on `/accounts/:id/user_lists.json`, added `Param::List` array parsing for `user_list` (sent by React Add People / Temporary Enrollment UI), and aligned `missing[].type` (`sms`/`email`/`pseudonym`) with `UserList::Parsing`.
   - Gate 1 (`rust/scripts/users-accounts/w10_user_lists_diff.sh`): **9/9 identical** (string & array `user_list`, `cc_path`/`unique_id`/`sis_user_id`, account context, refused teacher SIS, refused student 403, anon 401).
   - Gate 2 (7 files / 18 check-suite ids): **18/18 pass in both modes** (`add_people_spec.rb` `41s->20s`).
   - Gate 3: **12 `served="rust"`**, **0 `"database error"` fallbacks** (remaining proxies are `user_list RFC name-addr parsing` and `user_lists v1 parser`).

## Left (largest first)

- Unregistered `GET /profile/settings` (70 reqs) + `profile#show HTML page` when `!enable_profiles` (subset of 13): handler (`profile_settings.rs`, with explicit `can_read_sis` guard before emitting `sis_user_id`), Gate 1 setup/diff scripts, and grouped spec list saved in `/scratch/wave10-leftovers/users-accounts/`. Needs the 6 DB helpers added to `users_rows.rs`, `settings_data` made `pub(crate)`, route wired in `users.rs`/`extra_actions.rs`, and Gates 1-3 run.
- Theme editor (`GET /accounts/:id/theme_editor`, `theme-preview/`, `brand_configs`, ~44 reqs).
- `accounts#settings non-empty announcements` (14) + `non-empty alerts` (8).
- `users#update complex field` (13) + `name without sortable_name` (2).
- `users#create` web form / advanced registration / pseudonym / unauth self-reg (32 total).
- Pre-existing `users_rows::course_score_statistics_for_courses` SQL bug (`column "count" does not exist`) hit on teacher `GET /grades` (6 hits in Target 6 Gate 2).
- `users#masquerade GET bare layout` (8) + `user_lists` RFC name-addr & v1 parser.

## Security Notes

- Every Gate 1 harness explicitly tested refused users (student and anonymous, plus non-SIS teacher on `user_lists` and unauthorized other user on `/grades`), confirming exact status-code and body parity with Rails.
- `accounts#update` enforces `manage_account_settings` before any write and gates privileged fields (`manage_storage_quotas`, `manage_site_settings`, `site_admin.manage`, `manage_sis`, `manage_nav_menu_links`, course template rights) identically to Rails.
- `accounts#settings` renders Impact settings only when `site_admin.manage` is granted.
- `users/pages.rs` (`/grades`) checks `manage_grades`/`view_all_grades` before exposing unoverridden `current_score` vs `override_score`, and hides totals when `display_totals_for_all_grading_periods` is false and period `0` is selected.
- `user_lists` enforces `read_sis`/`manage_sis` for `sis_user_id` searches and never broadens `trusted_account_ids` beyond `site_admin` when the caller holds an active `site_admin` pseudonym.
- Drafted `profile_settings.rs` in leftovers explicitly checks `can_read_sis` before including `sis_user_id` in `ENV.PROFILE`.
