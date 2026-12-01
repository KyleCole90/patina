# Wave 15: users-accounts (slot 7)

Start `2026-11-30T21:15Z`, end `2026-12-01T01:55Z`. Gate 1 = `rust/scripts/users-accounts/w15/side.sh <name>` (fresh setup per side; status, body and a DB dump), compared after normalizing ids, uuids, tokens and layout whitespace (`/scratch/wave15-leftovers/users-accounts/tools/fd.py`). Gate 2 = check-suite ids per spec file, release builds, slot 7. Gate 3 = `served=` in the Rust log captured during gate 2. Final gates ran on builds rebased onto `38ffd87b3f0` (first four commits) and `7347802e3a1` (last two).

Commits (cp14 requests moved):
- `5ff32334f30` (8): profile#settings dismisses the bouncing channel message (2; saved after the page renders, so a later fallback never repeats the write); `known_user` keeps its integer id and shows the saved preferences. Logged-out shared_brand_configs writes (3, "no site admin"): Rails' policy check creates Site Admin, so `accounts::Perm::load` now does too in test mode, as `page/shell.rs` already did. `GET /profile/<no route>` renders the router 404 page (1). users#api_show of a user merged away (2) checks the accounts of `active_merged_into_user`, as `check_accounts` does.
- `9792dea6e6e` (3): `POST /api/v1/users/self/tokens/:id` with `_method` (2); `POST /users/:id/pseudonyms`, the Add Login modal (1). Its 400s stay with Rails (see below).
- `658a68dec13` (1): courses#users with an invalid page answers Folio's 404.
- `cbaf5c2e25b` (shared, chrome.rs): the router 404 page renders with fullpath `/404`, as ExceptionsApp does, so no nav item is active.
- `66d22e0b5d4` (1): users#show lists a `creation_pending` enrollment as "Pending".
- `c90f7b654c9` (1): users#create with `enable_sis_reactivation`. Rails validates the request's login fields but never saves them (the login is loaded apart from `@user`), so the port does the same.

Gate 1: sbc 4/4, bounce 3/3, tok 5/5, psc 7/7, misc 10/10, merged 15/15, ushow 2/2, sisr 3/3, with the DB dumps equal (sisr counts every table a request wrote). The gates include refusals: logged-out users, another user's token, a student adding a login, a stranger reading a merged-away user, a non-admin creating a user.
Gate 2: in Rust mode, shared_brand_configs 8, communication_channels 8, profile 51, people/users 15, direct_share_import 8, pseudonyms_api 45, courses_api 427, accounts_api 194, users_api 274, temporary_enrollment 5, new_user_search 17, admin/accounts 6 all had 0 failures. The same files had 0 failures Rails-only.
Gate 3: every target request ran in Rust: shared_brand_configs 8/8, token override 7/7, web login create 1/1, `/profile/null` 1/1, users create 18/18, the invalid-page and merged-user 404s. Proxied on these routes: profile/settings 2 (several access tokens, a user locale), users#show 1 (order ties), and merge 2.
Gate 4: making the web login create ignore the password fails `people/users_spec.rb:27` in Rust mode. Reverted.

Left:
- Real blockers: csp_settings with external tools (2) and accounts#settings external_integration_keys (1) depend on stubs in the spec process (w14). "Several access_tokens" and users#show "enrollment order ties" read rows with no ORDER BY. media_download needs Kaltura. For include_deleted_users, Rails answers 500.
- LTI developer key (1): needs `Lti::Registration#canvas_configuration` and `internal_lti_configuration`, which no area has ported yet.
- test_ldap_connections (1): opens a TCP socket to the LDAP host (w14; the controller belongs to page-shell).
- User merge with enrollments (2): not ported, because it is too large for this wave (enrollment conflicts, `Enrollment#destroy` side effects, merge-data records). The brief allowed leaving it.
- Pre-existing bug, not fixed: the pseudonyms API 400 bodies are flat (`{"unique_id": [...]}`), but Rails nests typed errors under `errors` (page-shell's `routes/auth/pseudonyms.rs`). The web create hands its 400s to Rails because of this.

Cost: Rust crates +529/-30 over 6 commits; gate scripts +411. Shared-layer changes: `cbaf5c2e25b` (chrome.rs), plus single hunks in `courses.rs` and `routes/auth*`, each in its own commit. Slowed by 15-25 minute release builds and two rebases (HEAD changed `page/` under the gates).
