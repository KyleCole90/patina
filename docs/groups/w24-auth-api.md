# Wave 24 auth-api

From `dbbdce41e99`, slot 2. Area: `web/src/api/**`, `web/src/session*.rs`,
`web/src/auth.rs`, `routes/security*`.

## Counts

Literal `Fallback(` occurrences in the area:

| File | cp23 (`dbbdce41e99`) | now |
|---|---|---|
| `session.rs` | 16 | 0 |
| `routes/security.rs` | 5 | 2 |
| `api/mod.rs` | 26 | 26 |
| `api/raised.rs` | 8 | 8 |
| `api/locale.rs` | 7 | 7 |
| `api/format.rs` | 3 | 3 |
| `api/find.rs` | 2 | 2 |
| `auth.rs` | 2 | 2 |
| **total** | **69** | **50** |

About 17 of the `api/mod.rs` lines are the sentinel constants Rust
renders itself (`NOT_FOUND`, `RAISED`, `NO_ROUTE`, ...), not proxies.
Proxied counts: cp23 had 0 proxied requests in and out of the check
suite; the sites removed here were reachable only outside it.

## Changes

Commits: `039fffb3e98` (security#jwks), `61e11998fbf` (session
tokens, request bodies, `_method`, active-only session logins).

- `initiate_session_from_token` (every action, pages and API) is ported:
  the login (session reset keeping `oauth2`, `pseudonym_credentials`,
  `used_remember_me_token`), the pseudonym save (`updated_at`, and
  `last_request_at` past Authlogic's 10-minute threshold), masquerade
  (`become_user_id` when `can_masquerade?`), mobile consent keys, the
  redirect (`return_to`, the OAuth2 confirm step, or the URL without
  `session_token`, rebuilt as Rack's `parse_query`/`build_query` and
  checked as `URI.parse` does), and its raises: a suspended pseudonym
  (`SessionInvalidError`, session reset), a missing masquerade target
  (404 page, or the API's JSON 404, with the new session), bad URIs,
  `UnsafeRedirectError`. A raise renders on the same request; the
  exception page's filters would otherwise run the token filter again.
  `SessionToken.parse` refuses unknown keys, as Rails' kwargs do.
- `require_reacceptance_of_terms`: the verifier exemption (files#show
  with a `verifier`) and the dummy root's template error; the terms page
  is a halted before_action, so `no-cache`, not `no-store`.
- Session login accepts only an `active` pseudonym (Authlogic's
  `validate_magic_states`); a deleted one no longer logs in.
- `security#jwks`: stored keys normalized as `JSON::JWK` does (RSA `e`/`n`
  through BN, EC curve checks for P-256/P-384/P-521/secp256k1, `oct`,
  each malformed shape's Ruby error), consul errors raised as
  `Diplomat::UnknownStatus`, and Cache-Control normalized as
  `merge_and_normalize_cache_control!` does, XHR included.
- Request bodies (`api::run`): Rails' JSON media types, non-object JSON
  as `_json`, `ParseError` (an ErrorReport and an empty 400), bodies no
  parser reads ignored, POST without a content type read as a form;
  Rack's refusals (type conflicts, >4096 params, nesting past
  ActionDispatch::ParamBuilder's 100, a multipart body with no boundary)
  answer Rails' failsafe 500. Depth limits re-measured on Rails 8.
- `Rack::MethodOverride`: a POST whose `_method` (or
  `X-HTTP-Method-Override`) names another verb is routed again under it,
  instead of going to Rails.

## Left

- `api/mod.rs`: sentinels (rendered by Rust); `From<CtxError>` while
  `CtxError::Unsupported` exists; `CSRF token` (a sentinel the callers
  render); `non-form request body` (a JSON body for a form-only handler:
  each handler's owner); `multipart part Rust doesn't model` (files);
  `JSON nested past serde_json's limit` (Rails parses to ~740, Rust's
  parser stops at 128); `JSON body Oj words its own way` (Oj's messages
  for blank/trailing bodies; a port of Oj's error paths).
- `routes/security.rs`: `stored JWK that isn't JSON` (Oj's message) and
  `Cache-Control the response commit raises on` (rendered by Rails'
  ExceptionsApp with doubled meta; config-only).
- `api/find.rs`, `api/format.rs`: callers pass the reasons (accounts,
  courses, outcomes_rubrics, quizzes owners).
- `api/locale.rs`: translated text (each caller's owner) and the
  `browser_locale` save, which runs `User#infer_defaults` (users-accounts).
- `api/raised.rs`: YAML codec gaps in `canvas_core::yaml` and module YAML
  shapes (modules).
- `auth.rs`: `CtxError::Unsupported` conversions.
- Not mine, seen in gate 1: Rust API responses omit the
  `_normandy_session` cookie Rails sends under the test pseudonym header
  (same on a HEAD binary); the anonymous terms page needs `Shell::load`
  without a login (shell); `POST .../modules/:id/collapse` answers JSON
  where Rails renders the HTML 404 (modules).

## Gates

- Gate 1 (`rust/scripts/w24-auth-api/run.sh <set>`, slot 2): tokens 54/54;
  jwks 9/9 for jwk_1..5, and jwk_6/7 differ only where they go to Rails
  on purpose; override 7/8 (`_method=LINK` to Rails); terms 4/6 (the two
  left are shell's and modules'); bodies match except the pre-existing
  `_normandy_session` cookie and the two Oj-worded bodies sent to Rails.
- Gate 2 (both-modes, check-suite ids): terms_of_use_spec 9,
  login_logout_spec 10, auth_spec 34, external_tools_api_spec 55; 0
  failures external and rust.
- Gate 4: one mutant (no pseudonym save at token login; failsafe 400)
  dropped tokens to 15/54 and flagged every failsafe case in bodies.
- `session.rs` took rust-port's `enrollment_uuid` change (5ccd2f1f97a)
  by a clean 3-way merge after the gates; the commit guard built it.
