# w22 auth: login, logout, OTP, tokens, pseudonyms, comm channels

Slot 1. Area: `routes/auth*`, `api*`, `session*`, `auth*`,
`routes/security*` under `rust/crates/web/src`. The worktree started on
rust-port `e132e0b48a8` and moved onto each landed commit in turn. The
gate kit is in `rust/scripts/w22-auth/` (`run.sh SET`, `seed.rb`,
`cases.py`, `diff.py`).

## Commits

- `ff45abd0c9e`: delegated logout (CAS, OIDC end_session, SAML stays
  in Rails), MFA `required_for_admins` and OTP remember-me, the
  ms-office empty answer, wrong-account login, the discovery
  `&message=`, the delegated "Failed to Log In" page, tokens'
  `require_password_session`, and the pseudonym web create (account
  association and `update_root_account_ids` job).
- `9705307a0a6`: logout as Rails 8 does it. `reset_session` sets
  `flash = nil`, so `flash[:logged_out]` never survives and the logout
  landing page cannot be reached. GET `/logout` gets the cache_buster
  headers. Logout CSRF and an OIDC nonce mismatch get the 422 page in
  Rust. Pending OTP keeps the flash, the logout confirm page shows one,
  pseudonym create answers HTML, and the SSO button markup matches.
- `b0b443814b7`: the mobile login page (`login/canvas/mobile_login` in
  the `mobile_auth` layout, new `mobile_login.rs`) for phones and
  tablets while the new login UI is off. A bad OAuth2 state JWT is
  answered like an expired one, because `Canvas::Security::TokenExpired`
  is an alias of `AuthenticationError`. Nonce claim shapes.
- `12b955b8c7e`: communication channel create. An invalid address gets
  the 400 email error, a missing param raises NoMethodError, and a
  `banned_email_domains` root falls back. Before this commit Rust skipped
  that validation and created the channel. A new channel copies
  `users.root_account_ids`, which Rust also had wrong. Token `permit` on
  a string or array token. ErrorReport `SERVER_PORT` is 443 behind an
  https proxy (Puma's `default_server_port`).
- `544b4c68053`: the mobile page's `js_env` serialization can't fail,
  so it no longer has a fallback.

## Counts

- Area `Fallback(` sites: **330 -> 305**. 330 is at `e132e0b48a8`; 305
  is `544b4c68053`.

| File | Before | After |
|---|---:|---:|
| `routes/auth/oidc.rs` | 48 | 42 |
| `routes/auth/login.rs` | 34 | 30 |
| `routes/auth/cas.rs` | 12 | 8 |
| `routes/auth/cc_extra.rs` | 9 | 5 |
| `routes/auth/tokens.rs` | 13 | 9 |
| `routes/auth/saml.rs` | 11 | 8 |
| `routes/auth/login_redirect.rs` | 10 | 9 |
| `routes/auth/otp.rs` | 14 | 13 |
| `routes/auth/providers.rs` | 20 | 19 |
| `routes/auth/pseudonyms.rs` | 15 | 14 |
| `routes/auth/mobile_login.rs` | 0 | 2 |
| `api/mod.rs` (other workers' commits) | 24 | 26 |
| Other area files | 120 | 120 |

  `communication_channels.rs` stayed at 14. Three fallbacks are now Rust
  answers, but there are three new narrower ones: an address only Mail
  can judge, a banning root, and a non-hash param. `mobile_login.rs`
  replaced the one "mobile login page" fallback with two (a non-English
  locale, a brand config).
- cp21 proxied hits in the area: 'session state' (1, `login_spec`) is
  fixed. The flash's `delegated_message` no longer counts as session
  state. 'page without a login' (2, `integration/course_spec`) is not in
  this area (see below). Unregistered routes: 0.
- Gate 1 (`run.sh all`, 117 cases): every case matches Rails except
  these:
  - The proxied OTP setup page (random QR secret).
  - `/profile/settings` under remember-me (users, see below).
  - Rows that differ only by random values: bcrypt salts, API keys,
    `lti_guid`.
- Gate 2 (`both-modes.sh --only "external rust"`, 13 check-suite files:
  tokens, pseudonyms, auth, authentication providers, login/logout,
  sign-in, profile, profile admin, session timeout, communication
  channels API and selenium, profile communications): 255 examples, 0
  failures in both modes.
- Gate 4: `mutation.patch`, `mutation2.patch`, `mutation3.patch` and
  `mutation4.patch` were all caught.

## Left, and whose it is

Outside this area:

- 'page without a login' (cp21, 2 hits): the anonymous course home and
  quiz pages are proxied. Owners: courses (`courses/home_html.rs`,
  `Shell::load`) and quizzes (`show_page`).
- `password_session_redirect_call` (`routes/users.rs`, `35b410833b2`)
  always sends the halted `no-cache` headers. A web page such as
  `/profile/settings` under remember-me needs `no-store` plus `Pragma`.
  Owner: users.
- `page/error_pages.rs` writes an ErrorReport, then falls back with
  "flash with a session write" when the session has a flash, so Rails
  writes a second report. Owner: page/error pages.
- The shared error page's User context leaves `canvas_k6_theme` and
  `lti_asset_processor_course` null where Rails has false. Because of
  that, the pseudonym HTML `render :new` (MissingTemplate 500) still goes
  to Rails, which is safe because nothing has been written. Owner:
  page/error pages.
- Two features need a new crate, so the coordinator decides: non-ASCII
  unique ids (`Pseudonym.normalize`, stringprep) and the OTP setup page
  (a QR PNG).

In this area, by cause:

- Outbound identity-provider flows: the OIDC/OAuth2 token exchange and
  callbacks past `get_token`, SAML responses and single logout, and CAS
  ticket validation. A gate needs a mock IdP.
- LDAP: login, JIT, and the provider test endpoints. A gate needs an
  LDAP server.
- Login pages in other locales or with a brand config (the mobile and
  classic pages), recaptcha, observer self-registration, and search
  indexing.
- `security.rs`: `redirect_proxy` claim shapes and jwks key shapes.
  Each needs a crafted JWT or key.
- Sentinels and infrastructure in `api/` that are not proxy sites
  (`NOT_FOUND`, `RAISED` and the like), and fallbacks for failures that
  cannot happen (getrandom, header encoding).
