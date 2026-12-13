# Wave 24 auth routes

From `dbbdce41e99`, slot 1. Area: `routes/auth.rs` and `routes/auth/**`.
Literal `Fallback(` lines went from 170 to 133 (37 fewer).

## Landed

- `92497771b1b` adds `stringprep` and `unicode-normalization` to
  Cargo.lock.
- `dcd3a3a1983` contains the following changes:
  - **Login normalization:** `crypto::normalize_unique_id` ports
    `Pseudonym.normalize` (stringprep with NFKC, and the prohibited
    code point error). The login, channel, OTP and pseudonym callers
    use it instead of proxying.
  - **Missing records:** missing users, roots, codes and canvas
    providers return the not-found and login-required sentinels
    instead of proxying. A deleted root still accepts pseudonyms.
  - **Login order:** MFA and terms errors now raise after the login
    writes and the audit insert, as Rails does. Covered cases:
    - a bogus or mixed `mfa_settings` value;
    - a SOC2 date that doesn't parse (shared
      `time_parse::string_to_time`).
  - **Session:**
    - A voided session touches `last_request_at` and clears its
      remember-me cookie after rendering.
    - `forgot_password` forgets the session id when there is no
      session cookie.
  - **OAuth2:**
    - `DELETE /login/oauth2/token` logs out the provider session.
    - It returns 400 without a token.
    - Success adds `cache_buster` and the web session cookie.
  - **LDAP:** the connection test reports `Unknown host` for a nil host
    and port.
  - **Auth settings page:**
    - Globally configured plugins are shown.
    - The SAML entity id gets a default and is saved.
    - A SAML entity id that isn't a String raises Rails'
      `ActionView::Template::Error`.
  - **Other fixes:**
    - Discovery URLs that aren't strings raise `URI::InvalidURIError` or
      the `to_model` error.
    - The token list pages with LIMIT/OFFSET.
    - A fake student gets a 401 JSON response.
  - **Gate scripts:** `rust/scripts/w24-auth-routes` (cases
    `w24_tokens`, `w24_accounts`, `w24_batch`; seed `w24.rb`).

## Gates

- **Gate 1:** `w24_batch` is 23 of 30 identical; `w24_tokens` is 4 of 4;
  `w24_accounts` is 16 of 18. The 7 `w24_batch` cases that differ:
  - `saml_unset`, `saml_str` and `github global`: the provider forms
    differ in whitespace, the debugging block, the
    `/login/canvas?id=` text and the "Last" option. These
    differences were already in HEAD.
  - `saml_int` and `saml_sym`: the 500 page lacks the action's title,
    CSS and active tab. A `saml_sym` message also has a random class
    address. Rails only ever stores a String, so a user can't reach
    either case.
  - Two cases whose only difference is a random `token_salt` in a DB
    row.

  The 2 `w24_accounts` cases that differ are `.json` debugging
  variants. Those are unregistered routes that the catch-all proxies,
  not Fallback sites.
- **Gate 2:** 17 spec files in external and rust modes all pass, except
  for two failures that aren't caused by this code:
  - `oauth_spec.rb:115` failed once and passed 3 of 3 reruns.
  - The external run of `forgot_password_page_spec` hit a Selenium
    `URI::InvalidURIError` in the webdriver harness.
- **Gate 4:** with the NFKC normalization mutated, the fullwidth and
  plain cases were 0 of 3 identical, so the gate caught the mutation.
- **Write safety:** `check.py` reports nothing under `routes/auth`.

## Left (133)

| Count | Site | Owner or reason |
|------:|------|-----------------|
| 42 | `oidc.rs` | OIDC flow, deferred sub-port |
| 15 | `login.rs` | LDAP login (no LDAP server to gate against), OTP and SAML hand-offs |
| 12 | `providers.rs` | LDAP binds and searches |
| 11 | `otp.rs`, 7 `otp_extra.rs` | OTP flows (SMS, Duo-style re-entry) |
| 8 | `cas.rs` | CAS ticket validation |
| 7 | `saml.rs` | SAML ACS and metadata |
| 7 | `pseudonyms.rs` | `pseudonyms#create` HTML error page and SIS paths |
| 6 | `login_pages.rs` | invalid `client_id` or a hard-deleted developer key, reCAPTCHA through Vault, and "login/canvas outside test mode" |
| 5 | `sns.rs`, 5 `communication_channels.rs` | SNS endpoint creation; credentials come through encrypted credentials or Vault (shell / inst_access) |
| 4 | `oauth2.rs` | OOB page without a login or with session state (shell); `client_credentials` (LTI) |
| 3 | `redis_client.rs` | Redis client errors |
| 1 | `login_redirect.rs` | page without a login (shell) |

Shell owns the page-shell support for logged-out and session-state pages:
`login_redirect`, OAuth2 OOB, `logout_landing` and `logout_confirm`.
