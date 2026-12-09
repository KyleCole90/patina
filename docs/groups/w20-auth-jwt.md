# Wave 20: auth-jwt (slot 1)

Area: `routes/auth`, `web/api`, services JWTs. Base `b6cc6d6f42a`.

## Changes

Commit SHAs are in `git log --grep` order below; see the final report for the
SHAs as landed.

1. db: `context_exists` knows Account (RCE contexts on account pages).
2. sns: an ARN without 6 parts no longer panics (`then_some` indexed eagerly).
3. jwt: services JWT bearer tokens are decoded in Rust
   (`page/services_jwt.rs`: HS256 JWS around dir/A256GCM JWE, test secrets
   only with `X-Canvas-Test-Rcs-Host`), and `rich_content_context` is shared.
4. refresh: `POST /api/v1/jwts/refresh` fully in Rust, every Rails outcome
   (200, 400 invalid refresh, 401, 404, 500 shapes) matched.
5. otp: `check_pending_otp` in Rust for GET pages and API calls (403 XHR
   text, destroy session plus 302 to /login), and the authenticator-app
   `login/otp` page. Adds `Page.meta_tags` and `page::vary_accept`.
6. aut: the InvalidAuthenticityToken page matches Rails' cache headers and
   omits x-canvas-user-id; the XHR form sends Vary.
7. mock_lti: with a key, cache buster, Vary, and no session write/log.
8. login: `GET /login/session_token` in Rust (JSONToken with the
   `_binary` signature), and the delegated_message "Failed to Log In" page.

Gates: gate 1 (both servers, HTTP plus DB diff, logged-out, bad-token and
wrong-domain cases) clean except the global API diffs; gate 2 on 19 spec
files, failure sets equal (rce_next:1357 is flaky in both modes); gate 4
mutant (`invalid_domain = false`) caught by refresh-rcs-WRONGDOMAIN.

## Fallback( counts (base -> end)

| path | before | after |
|---|---|---|
| routes/auth | 245 | 254 |
| api | 53 | 54 |
| routes/chrome.rs | 35 | 43 |
| routes/lti/launches.rs | 60 | 59 |
| auth.rs, routes/auth.rs, page/error_pages.rs | 16 | 16 |

The count went up: rare branches of newly ported paths (flash on a pending
OTP, remember-me cookie, masquerade on session_token, odd return_to URLs,
jwts refresh shapes Rails 500s on) fall back instead of the whole route.

## cp19 proxied reasons addressed

jwts refresh (77), check_pending_otp (2), session_token (1), CSRF token (1),
login flash delegated_message (1), login/otp authenticator app (1),
mock_lti (1).

## Left, and why

- Unregistered routes: otp cancel/send_via_sms/destroy, one_time_passwords,
  pseudonyms show/edit/new, cas, clever, saml_idp_discovery. Not reached
  before the power-loss deadline.
- `needs_cookies` page; check_pending_otp on non-GET and with the
  login_registration_ui_identity flag.
- account_calendars check_pending_otp (calendar owner), "page without a
  login" (courses owner), openid_configuration (owner unclear).
