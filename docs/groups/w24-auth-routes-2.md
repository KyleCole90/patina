# Wave 24: auth routes, round 2

Round 2 ported the three login flows that round 1 left proxied as a whole:
OTP, OIDC and CAS. SAML response consumption is still proxied.

## Commits

- `9e80d1ae60f` Cargo.lock: add qrcode for the OTP setup page
- `90452640009` auth: port the OTP, OIDC and CAS logins

## What changed

- **OTP** (`otp.rs`, new `totp.rs`, `qr_png.rs`, `otp_mail.rs`):
  - Setup and verify.
  - TOTP with drift.
  - SMS channel creation and sending.
  - The QR code PNG, byte-identical to rqrcode.
  - Remember-me cookies.
  - The XHR pending-OTP case.
  - The missing-template answers.
- **OIDC** (new `oidc_login.rs`):
  - The token exchange, with `client_secret_basic` or `client_secret_post`.
  - oauth2-gem error and no-token messages.
  - Claims checks: audience, issuer, nonce, `iat` and `exp`, and HS* signatures.
  - The userinfo fetch.
  - Provider pseudonym lookup.
  - `unknown_user_url`.
  - Session keys for single logout.
- **CAS** (`cas.rs`):
  - `proxyValidate`, including the CAS 1.0 form.
  - `BadResponseException` 500s.
  - The problem flash.
  - Unattached pseudonyms on the domain root.
- **Shared successful login** (new `login_success.rs`):
  - Canvas, OTP, OIDC and CAS logins all go through `successful_login`.
  - Errors after the session write map to `Fallback::after_write`.
- **Sessions** (`session.rs` and `auth.rs`; the shell and auth-api areas
  own these files):
  - A session from a CAS or OIDC login was always Unsupported.
  - Rust now serves it when Rails' single-logout key is absent from redis.
  - Rust still proxies it when the key is present (`invalidate_session`)
    or the session has an unreadable shape.

## Gates

- **Gate 1:** run against a fake IdP, container `w24-idp-1` running
  `rust/scripts/w24-auth-routes/idp.py`. It serves OIDC token and userinfo,
  and CAS `proxyValidate`.

  | Set | Identical |
  |-----|-----------|
  | `w24_otp` | 34 of 34 |
  | `w24_oidc` | 39 of 39 |
  | `w24_cas` | 20 of 21 |

  The one CAS difference is the known divergence below.
- **Gate 2:** 13 spec files pass in external and rust modes with 0
  failures:
  - `auth_spec`
  - `authentication_providers_api`
  - `pseudonyms_api`
  - `communication_channels_api`
  - `login_logout`
  - `sign_in_page`
  - `profile`
  - `oauth`
  - `authorization/auth`
  - `sessions_timeout`
  - `communication_channels` (selenium)
  - `terms_of_use`
  - `forgot_password_page`
- **Gate 4:** with the OIDC nonce check inverted, 17 of 39 cases differed,
  so the gate caught the mutation.
- **Write safety:** `check.py` reports no new flags in the touched files.

## Known divergence

When a CAS server returns text that isn't XML, the `BadResponseException`
ErrorReport embeds the XML parser's error text. Rails gets that text from
REXML and Rust from roxmltree, so the wording differs. The status, page and
flash match.

## Counts

- `Fallback(` in `routes/auth.rs` and `routes/auth/**`: 133 before, 130
  after.
  - The flows' old whole-flow fallbacks are gone.
  - The count stays high because the new code falls back on narrow
    unported shapes, each named, before the code or ticket is spent.
- Proxied in the check suite: 0 before, 0 after.
- Crates added: `qrcode` 0.14, plus `crc32fast` and `sha1`, already in the
  lockfile, as direct dependencies of canvas-web.

## Left (130)

| Count | Site | Owner or reason |
|------:|------|-----------------|
| 41 | `oidc.rs` | Edge shapes: non-scalar params, debugging, timeout protection, provider on another shard, backchannel logout signatures |
| 9 | `oidc_login.rs` | JIT provisioning, federated attributes, JWKS (RS*/ES* signatures), other token auth methods; IdP claim shapes after the code is spent |
| 15 | `login.rs` | LDAP logins (no LDAP server to gate against); SAML ACS; SAML single logout; `logout_landing` and `logout_confirm` (shell) |
| 12 | `providers.rs` | LDAP binds and searches |
| 8 | `cas.rs` | JIT provisioning, federated attributes, timeout protection, debugging, unparsable `auth_base` |
| 7 | `saml.rs` | SAML ACS and metadata. The ACS needs XML-DSig verification and decryption, which no crate provides without libxmlsec1 on musl. This needs its own crate decision. |
| 7 | `pseudonyms.rs` | `pseudonyms#create` HTML error page and SIS paths |
| 6 | `login_pages.rs` | Invalid `client_id`, reCAPTCHA through Vault, `login/canvas` outside test mode |
| 5 | `otp_extra.rs` | `external_auth_observers` redirect, the OAuth1 callback |
| 5 | `sns.rs`, 5 `communication_channels.rs` | SNS endpoint creation; credentials through encrypted credentials or Vault (shell / inst_access) |
| 4 | `oauth2.rs` | OOB page (shell); `client_credentials` (LTI) |
| 3 | `redis_client.rs` | Redis client errors |
| 2 | `otp.rs` | The CSRF and generic fallback arms of the handler wrapper |
| 1 | `login_redirect.rs` | Page without a login (shell) |
