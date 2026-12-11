# Wave 21: auth-jwt (slot 1)

Area: `rust/crates/web/src/routes/auth*`, `rust/crates/web/src/api*`, `rust/crates/web/src/auth.rs` (login, OTP, SNS, services JWTs, `inst_access_tokens`). Base `be5a2440620`.

## Landed / Queued Commits

1. **`e43d1b4fe5e`** — `auth: port delete_push_token SNS endpoint deletion`
   - Ports `DELETE /api/v1/users/self/communication_channels/push` SNS `DeleteEndpoint` SigV4 call and error handling (clears all 5 cp20 out-of-suite hits).
   - Fixes `route_actions.rs` literal match across `SUITE` and `FULL` so `ErrorReport` records `n=delete_push_token`.
2. **`28bda2ec925`** — `auth: port remember-me login/logout and login/canvas headers`
   - Ports `pseudonym_credentials` remember-me cookie verification, login, and logout deletion (clears 13 cp20 `security_spec` hits from `2bf1d9a7d5a`).
   - Fixes cp20 Left items on `POST /login/canvas`: `cache-control: no-store` / `pragma: no-cache`, client IP recorded over HTTPS, Canvas/LDAP logout redirect `/login/canvas` + `flash[:logged_out]`, and preserves `users.updated_at`.
3. **Batches 2–4** (`auth: port 25 auth/jwt routes, otp, needs_cookies, api/find`, queued as `req.1796956156266346346.TUcm` on base `2e64355850e`; see `git log --grep "port 25 auth/jwt routes"` for final SHA):
   - **All 25 previously unregistered Rails routes** in the `auth-jwt` area:
     - High tier (3): `GET /api/v1/login/session_token` (`session_token.rs`: 7 -> 0 fallbacks), `POST /api/v1/jwts` (`jwts.rs`: `rich_content`, `ui`, `scone`, `autopilot`, symmetric/asymmetric/unencrypted, `allowed_audiences`, `require_non_jwt_auth`), `POST /api/v1/inst_access_tokens` (`jwts.rs` + `inst_access.rs`: RS256 JWS + RSA-OAEP / A128CBC-HS256 JWE, `+200` throttle cost).
     - Medium tier (15): `DELETE /login/otp/cancel`, `POST /login/otp/sms`, `DELETE /users/:user_id/mfa`, `GET /users/self/otps`, `DELETE /users/self/otps`, `GET /login/cas/:id`, `POST /login/cas/:id`, `GET /login/clever/:id`, `GET /login/clever/callback`, `GET /login/google/:id`, `GET /login/microsoft/:id`, `GET /login/oauth/callback`, `POST /login/openid_connect/logout`, `GET /login/saml_idp_discovery/:id`, `POST /external_auth_observers/redirect_login`.
     - Low tier (7): `GET /profile/pseudonyms/{new,:id,:id/edit}`, `GET /users/:user_id/pseudonyms/{new,:id,:id/edit}`, `GET /pseudonyms/:pseudonym_id/change_password/:nonce` (merged onto `registration.rs` to avoid Axum path collision).
   - **Named wave 21 items**: `GET /login?needs_cookies=1` (401 HTML), `check_pending_otp` on non-GET requests (`api/mod.rs` + `login.rs`), `check_pending_otp` with `login_registration_ui_identity` flag (JSON 403).
   - **`api/find.rs`**: 10 -> 2 fallbacks (`ActiveModel::RangeError` on 19-digit overflow, `ActiveRecord::StatementInvalid` on binary hex, `default` / `site_admin` accounts).

## Verification

- **Batch 1**: Gate 1 18/18 identical & Rust-served (`users-w20/run.sh cp20` remember-me HTTP-identical & Rust-served); Gate 2 `both-modes.sh` on 5 specs (239 examples, 0 diff); Gate 4 caught both commits (16/18); `write-safety/check.py` = 0.
- **Batches 2–4**: Gate 1 74/74 identical & Rust-served (38 Batch 2 + 36 Batch 3/4); Gate 2 `both-modes.sh` on 9 controller specs (207 examples, 0 diff); Gate 4 caught mutations in `jwts.rs` (33/38), `otp_extra.rs` and `pseudonyms.rs` (34/36); `write-safety/check.py` = 0 on all auth/api/registration paths; `table_tests`, `inst_access::tests`, and `cargo check -p canvas-server --tests` pass cleanly on `2e64355850e`.

## Counts (Before `be5a2440620` -> After)

### cp20 proxied hits in area
- Before: **18** (5 `delete_push_token SNS delete_platform_endpoint` + 13 `security_spec` remember-me hits).
- After: **0** (all 18 cleared).

### Unregistered Rails routes (`rust_registered=no`) in area
- Before: **25** (3 high, 15 medium, 7 low).
- After: **0** (all 25 registered and ported).

### `Fallback(` counts across `routes/auth*`, `api*`, `auth.rs`

| Path | Before (`be5a2440620`) | After | Delta |
|---|---:|---:|---:|
| `rust/crates/web/src/api/find.rs` | 10 | 2 | -8 |
| `rust/crates/web/src/api/mod.rs` | 26 | 24 | -2 |
| `rust/crates/web/src/routes/auth/session_token.rs` | 7 | 0 | -7 |
| `rust/crates/web/src/routes/auth/cc_extra.rs` | 11 | 9 | -2 |
| `rust/crates/web/src/routes/auth/otp.rs` | 16 | 14 | -2 |
| `rust/crates/web/src/routes/auth/cas.rs` | 13 | 12 | -1 |
| `rust/crates/web/src/routes/auth/login.rs` | 35 | 34 | -1 |
| `rust/crates/web/src/routes/auth/jwts.rs` (new) | 0 | 0 | 0 |
| `rust/crates/web/src/routes/auth/oidc.rs` | 40 | 48 | +8 |
| `rust/crates/web/src/routes/auth/otp_extra.rs` (new) | 0 | 7 | +7 |
| `rust/crates/web/src/routes/auth/saml.rs` | 10 | 11 | +1 |
| Other unchanged files in area | 144 | 144 | 0 |
| **Total** | **312** | **305** | **-7** |

Note: Existing files dropped by **-23** `Fallback(` sites; newly registered external-IdP/SMS/observer routes added **+16** defensive fallbacks for unported external-IdP/SMS branches (`jwts.rs` added 0). Fifteen of the 24 matches in `api/mod.rs` are `Fallback` struct/constant/match plumbing, not fallback sites.

## Left, and Why

Stopped before the Batch 5 general `Fallback(` sweep due to the weekly Gemini quota wrap-up. Remaining items:

1. **General `Fallback(` sweep in `routes/auth/*` and `web/src/api/*`** (owner: `auth-jwt`):
   - Highest-leverage next wave clusters: `forbid_on_files_domain` shared helper (clears 5 sites across `oidc`, `cas`, `saml`, `login`, `otp`), `tokens.rs` (13), `otp.rs` (14), `pseudonyms.rs` (15), `login.rs` (34), `login_pages.rs` (29), `providers.rs` (20), `communication_channels.rs` (15), `cc_extra.rs` (9), `oauth2.rs` (7), `api/{raised,locale,format}.rs` (18).
2. **External network / IdP / delivery paths** (owner: `auth-jwt` / infra):
   - Live IdP exchanges (`oidc` token exchange and backchannel logout JWKS verification, `cas` reachable ticket validation, `oauth1` callback, `saml` assertion XML consumption, `ldap` TLS/bind/search/login).
   - `POST /login/otp/sms` SMS delivery (`Notification`/`DelayedMessage`) and Rails 8 `render text:` error when not configuring.
   - `POST /external_auth_observers/redirect_login` valid path (Rails 8 raises `TypeError` marshaling `ActionController::Parameters` in `EncryptedCookieStore`).
3. **Out-of-area items mentioned in w20**:
   - `page without a login` (4 cp20 hits): shared across `page/shell.rs`, `courses`, `discussions`, `pages`, `quizzes`.
   - `account_calendars` `check_pending_otp`: `calendar` owner.
