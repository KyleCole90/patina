# Wave 25: api-users (slot 13)

Area: `web/api/**` and `routes/users*`.

## Commits

- `713d6634bf4` api: parse request bodies as Oj does
- `7de7769c000` users: serve reCAPTCHA, locale saves and avatars

## Counts

| | Before (c920e64973f) | After |
|---|---|---|
| `Fallback(` in `rust/crates` | 895 | 879 |
| `Fallback(` in the area | 82 | 68 |
| Proxied in gate 2 (31 files) | — | 0 of 2,627 |

## What changed

- **Request bodies.** `api/oj.rs` ports Oj 3.17's mimic `JSON.parse`
  (`ActiveSupport::JSON.decode`), including its error text: path, line,
  column, `parse.c` line, the 126-byte cut, and the source up to the
  first NUL. The heuristic nesting check and the "non-form request body"
  fallback are gone. A JSON body whose leaves are strings or nulls reads
  as a form for `api::serve` handlers. Invalid UTF-8 in a string answers
  Rails' failsafe 500. Each of the following still goes to Rails, with
  a named reason:
  - nesting past Ruby's stack limit (a fitted cost model, 100 under the
    limit, because Rails sometimes writes an ErrorReport there)
  - Infinity, NaN and integers past 64 bits
  - numbers or booleans sent to a form handler
- **`User#infer_defaults`.** `routes/users/user_save.rs` ports
  `infer_defaults`, `set_sis_stickiness` and `assign_uuid` for the
  `browser_locale` and `preferences` saves. Locale inference, the shell
  and release notes use it, so those saves no longer fall back.
  `set_locale` runs before `/api/v1/users/:id`, the merge check and
  `user_json_value_by_id` load the user, as Rails' before_action does.
- **reCAPTCHA.** `routes/users/recaptcha.rs` ports `recaptcha_enabled?`,
  `Account#recaptcha_key` and `validate_recaptcha` through `CanvasHttp`.
  A raise maps through `canvas_http::ruby_error`. users#new and
  users#create serve it. Every page's `ENV.captcha_site_key` now reads
  the credentials (`page/env.rs`).
- **users#create.**
  - The session-state fallback is gone; `session[:oauth2]` uses
    `confirmation_redirect_after_login`.
  - `after_action :cache_buster` headers.
  - `create_self_registered_user` skips `load_user`: no `_csrf_token`
    cookie.
  - `log_session_id` is logged for a new API session.
  - `@context` is noted for ErrorReport `meta_headers`.
- **Avatars and user lists.**
  - The Onigmo avatar pattern raises `RegexpError` when invalid.
  - Prohibited codepoints raise `Net::IMAP::StringPrep::ProhibitedCodepoint`.
  - `/api/v1/accounts/:id/users` sorts a NULL `sortable_name` or `name`
    last ascending and first descending, as Postgres does.
- **Casablanca.** `accounts/settings_data.rs` now says
  `(+00:00/+00:00)`, as the other three zone tables do. Rails computes
  these labels from the current tz period (`I18nTimeZone#formatted_offset`),
  so every static table drifts when Morocco switches around Ramadan.

## Gates

- **Gate 1** (`rust/scripts/w25-api-users/run.sh`, slot 13), all
  identical: `ojbody` 33/33, `locale` 10/10, `ulist` 8/8, `avatar`
  30/30, `ucreate` 7/7, and `captcha` 9/9 with `AUTH_CAPTCHA=1`.
  - `ojbody` expects 6 cases to be proxied, the reasons above.
  - `captcha` mounts a hosts file that points www.google.com at
    10.255.255.1 and fd00::1, both blocked by CanvasHttp on both
    servers. The run refuses to start unless both containers resolve
    only to those addresses. An earlier IPv4-only entry let Rails reach
    the real siteverify over IPv6 (no secret was sent).
- **Gate 2** (31 check-suite files on users, registration, colors and
  people): Rust 729/729. Rails alone 728/729; the
  `parent_registration_page_spec` failure is Rails-only.
- **Gate 3**: served rust=2,627, proxy=0.
- **Gate 4**: mutant `truncate(126)` changed to `truncate(125)` in
  `oj.rs`. The `ojbody` case `long path` caught it in the ErrorReport
  row. The first try missed it because no case's message reached 126
  bytes, which is why that case was added.
- **Write safety**: the flags are identical to c920e64973f's.

## What is left in the area

| Site | Why | Owner |
|---|---|---|
| `api/mod.rs` multipart part | parts Rust doesn't model | files |
| `api/mod.rs` JSON depth, non-finite or 64-bit numbers, typed JSON to form handlers | Ruby's stack limit isn't deterministic; `Param` has no float or bool | api (next wave) |
| `api/raised.rs` YAML / TimeWithZone / module YAML shape | stored YAML shapes `canvas_core::yaml` can't read | modules |
| `api/find.rs` sis id, InstAccess deleted course | callers | callers |
| `api/locale.rs` non-English 401s and course locale | i18n of those texts | callers |
| `api/format.rs` | unknown formats | callers |
| `users/merge.rs` ×6 | cross-shard, test student, dependent callbacks | shell-dashboard |
| `users/create.rs` Enrollment Accepted | notification port | notifications |
| `users/recaptcha.rs` non-200 | raise text names a heap address | stays |
| `users/fuc_tail.rs` Google Drive ×3, `w16_b2` diigo, `w16_routes` bookmark_search | external services, no fake yet | users (next wave) |
| `users/extra_actions.rs` Kaltura | Kaltura client | files |
| `users/profile_api.rs` users#update session state | HTML redirect page state | users |
| `users/profile_update.rs`, `observers.rs` LDAP / SAML | auth | auth |
| `users/custom_data.rs` pv4, reply_from | shell / inbox | shell, inbox |
| `users/user_list_v1.rs` real shard | sharding | sharding |
| `users/pages.rs` unparsable grading standard | grading | grading |
