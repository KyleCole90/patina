# Wave 13: users-accounts (slot 4)

Start `2026-11-29T17:00Z`, end `2026-11-30T00:05Z`. Gate 1 = HTTP parity (`rust/scripts/users-accounts/w13_*`; `w13_side.sh <name>` runs a fresh setup per side and diffs status, body and DB rows), gate 2 = check-suite examples Rails-only vs Rust on slot 4, gate 3 = `served="rust"` in the Rust log during gate 2. Gate 4: dropping `move_channel_to_top` in profile#update failed `profile_spec.rb:146` (changes default email address); reverted. Each target's final gates ran on a build rebased onto HEAD.

Commits (cp12 requests moved):
- `c171f444fc9` terms `_method` POSTs (5 unregistered): g1 terms 6/6 with DB rows equal; g2 accounts 6/6, account_admin_terms 7/7. 1 is now Rust; 4 are named fallbacks ("term date change with courses"). Also fixed: bare dates in UTC zones, `stuck_sis_fields` rendered as a list, and override stickiness written sorted.
- `2834e91ea8a`, `a078987b676`, `a0c85891e0d`, `a8702155596` profile#update, the settings form (8 unregistered): names, time zone, locale, pronouns (`admin?`), email subscription, default email, password change with the session rewrite. g1 profile 16/16 with DB rows equal. g1 caught that a pre-registered user must get 401 (`require_registered_user`), now ported. g2 profile_spec 51/51; g3 8/8 Rust.
- `68ee8d0ac2b` self registration via `create::create` as nobody, since Rails skips `load_user` (5). The terms re-accept form, `redirect_to_previous` (4): session rewrite, flash, and `accepted_terms` recorded when terms are required. g1 caught that this was never recorded. Avatar block on the user's own profile (4). g1 selfreg 6/6, reaccept 6/6 (raw preferences YAML equal), profshow_av 9/9. g2 users_api 274/274, terms_of_use 9/9, oauth 11/11, profile_* 64/64. g3: no fallbacks left on these routes.
- `94aa8a089e0` `GET /accounts/:id/sis_import` page and its XHR JSON poll (4 unregistered): g1 10/10; g2 sis_imports 2/2; g3 4/4 Rust.
- `7f23add3e22` users#show inside an account shell (3 unregistered): g1 10/10, and the w12 `/users/:id` gate still 10/10. g2 accounts 6, new_user_search 17, people/users 15. 1 of 3 is now Rust; 2 hit the existing "admin, group, observer, merge or outcome rows". Settings page with one access token (2): g1 7/7; 1 is now Rust, 1 is several tokens (see below).
- `5ac3516a841` users#update with a plainly invalid email: the 400 after rollback (1). g1 6/6 with DB rows equal; g2 users_api 274/274.

Shared-layer change (backwards-compatible): `ba00aaa5eef` re-export `auth::check_require_acceptance_of_terms`.

Allowed diffs, normalized in the scripts: setup ids, uuids and timestamps; layout whitespace collapsed, as the w12 page diffs do; Rails' extra `log_session_id` cookie for a cookie-less client (w12); `known_user.updated_at`, because every settings GET touches the user on both servers.

Left, with reasons:
- Theme preview and brand_configs (16+7+5+4+1): POST compiles SASS through Node, and every page with a brand config falls back in the shared shell (`page/shell.rs`). Handed over from page-shell after this report: the shell refuses every custom brand config ("login/canvas custom brand_config" 5, brand-config "session state" 4). Porting brand configs must include making `page/layout.rs` emit Rails' brand CSS/JS links for a non-default config, in its own backwards-compatible commit.
- Auth provider debugging (4 GET/PUT/DELETE): `routes/auth*` belongs to page-shell (slot 2), so I left it to them.
- Term date change with courses (4): Rails touches courses and invalidates, then recalculates, the term's enrollment states (lock_version counts per pass need measuring) and republishes paced courses. Portable, not done.
- api_show of a merged-away user (2): Rails' `check_accounts` follows `active_merged_into_user` for every right. The Rust policy facts don't model the merge chain; that is shared policy work.
- Several access tokens on the settings page (1): `user.access_tokens` has no ORDER BY.
- users#create SIS reactivation (1): needs an update path through all of create.rs's writes. Not done.
- `Account.site_admin` creation in dev_keys (3) and `parent_account_id` reparenting (2): account-creation and subtree-association side effects. Not done.
- Kept from w12: `remove_from_root_account` cascade and merges with enrollments (enrollment side effects).

Cost: Ruby lines 22,286 (users + accounts, route-groups.md). Rust +1281/-401 over 10 commits, plus gate scripts +893. Slowed by: two edits that landed mid-build (I restarted the gates both times), the shared stash list across worktrees, and one commit-paths wait that outlived my timeout.

## Pass 2 (2026-11-30T00:40Z to 02:55Z, slot 4)

- `e398361471c` (shared, page shell) custom brand configs: the shell emits the compiled config's CSS/JS/JSON links, `ENV.active_brand_config`, theme color and the theme editor preview notice, for the root account's config or a `session[:brand_config]` preview. `Session` gains `brand_config` and `page_state_besides_flash_and_brand` (additive). Still falls back: parent chains, CSS/JS overrides, configs on other accounts, custom favicons, the notice inside a context. g1 `w13_side.sh brand|brandnew|brandclassic` 9/9 each (dashboard, course, login, real-cookie preview pages); g2 theme_editor 14, sign_in_page 11, profile 51, dashboard 36 in both modes.
- `c5cb3c40ec2` new login UI reads the brand logo, background and custom messages. Also fixed two older settings-page bugs the brand gate exposed: `PROFILE.login_id` order and `known_user.time_zone` as a tzinfo name. The classic login page builds its own layout and already differs from Rails with no brand config (pre-existing, outside this pass), so the classic page plus a brand still falls back. That includes the logged-in theme editor iframe previews.
- `ff36e256f6b` auth provider debugging (SAML, CAS, OpenID Connect; `_method` POSTs, Redis keys `auth_provider_debugging/<id>/<key>`): g1 11/11 (Redis state equal); g2 account_admin_auth_providers 33/33 Rust (1 Rails-only failure, Google config, line 354); g3 14/14 Rust.
- `094b58aaa2b` (shared) course enrollment state recalculation by type, plus `d584868e198`: term date and override changes on terms with courses (touch courses, invalidate, then recalculate states, users touched when their state changes; `lock_version` matches Rails). g1 termc 5/5 with DB rows equal (states, lock_version, touches), terms 6/6; g2 accounts 6, account_admin_terms 7, terms_api 47, courses_api 427 in both modes; g3 no fallbacks on terms routes. Paced courses still fall back.

Left: SIS reactivation (1), `Account.site_admin` creation (3) and `parent_account_id` reparenting (2) were not attempted (usage at 80%). `canvas-web` lib test `dev_keys::scopes::groups_in_first_seen_order` fails on HEAD; I didn't touch dev_keys.
- `30e9f6a4460` Site Admin developer keys page (5 cp12): site admin shell, `site_admin` endpoint param, `devKeysReadOnly` from the modify permission flag. g1 `w13_side.sh sadk` 6/6 (read-only role included); g2 account_admin_developer_keys 24/24 both modes; g3 31 Rust, 1 unauthorized fallback.
