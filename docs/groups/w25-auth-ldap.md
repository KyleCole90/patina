# w25-auth-ldap: LDAP, SNS, reCAPTCHA, Redis errors, OAuth2 pages

Wave 25, slot 5. Area: LDAP (test actions and logins), SNS and Vault
credential sites, reCAPTCHA, Redis client errors and the OAuth2 pages.

## Commits

| SHA | What |
|---|---|
| d223cc597d5 | SNS push endpoints |
| a12db05f3bf | LDAP test actions, LDAP logins and JIT, the JSON login answer |
| 63e4fe0a1c7 | `/enroll` CAPTCHA, the reCAPTCHA non-200 answer, Redis errors, OAuth2 OOB |

The gate scripts (`rust/scripts/w25-auth-ldap/`) and this report land in
their own commits.

## What Rust serves now

- **LDAP test actions** (`test_ldap_connections`, `_binds`, `_searches`,
  `_logins`): a Net::LDAP 0.20 port in `routes/auth/ldap_net.rs`. It
  covers the filter parser, BER, simple bind, `bind_as`, StartTLS and
  simple TLS. A rustls verifier reports OpenSSL's failure reasons.
  `ldap_provider.rs` ports `AuthenticationProvider::LDAP`: `auth_over_tls`,
  `internal_ca` checks, the TLS version and the timeouts. The controller
  quirks are kept: any search error is a 500 (`message` on nil), and login
  "400"s answer 200.
- **LDAP logins** (`ldap_login.rs`, wired into `login/canvas`):
  - `valid_arbitrary_credentials?` checks LDAP first, then the password
    when the login is passwordable.
  - `ldap_bind_result` runs under `Canvas.timeout_protection`
    (`canvas_http::protect`). A timeout or cutoff stamps
    `last_timeout_failure`.
  - The `identifier_format` lookup.
  - `infer_auth_provider`, which persists only under the login account's
    `persist_inferred_authentication_providers`.
  - `add_ldap_channel`, and `login_aac` set to the LDAP provider.
  - JIT provisioning: when a bind succeeds with no matching login,
    `provision_user(unique_id)` runs through the auth-oidc worker's
    `federated::provision`, with no provider attributes.
  - The JSON login answer now serializes the saved login row:
    `account_id` first, the in-memory inferred provider, and
    `cache_buster`'s headers. Before, it held the values from before the
    update.
  - A non-admin's HTML request to a test action gets Rust's unauthorized
    page. A logged-out JSON request gets no Bearer challenge and no
    session.
- **SNS** (`sns.rs` rewrite):
  - Credentials come from `vault::credential("sns_creds")`.
  - Requests are signed with SigV4 (`aws_sigv4::sign_post`).
  - The SDK's own errors are kept: InvalidARN, MissingRegion,
    InvalidRegion, MissingCredentials, `<Code>` or the HTTP status, and an
    empty message giving the class name.
  - `NotificationEndpoint#create_platform_endpoint` can take over an
    endpoint that exists with other attributes. It retries once when that
    endpoint is gone, then raises `FailedSnsInteraction`.
  - A blank push token answers 422.
  - An existing push channel is saved whenever
    `build_pseudonym_on_confirm` changes (nil becomes false).
  - The delete path (`cc_extra`) uses the same client.
- **reCAPTCHA**: the users worker's `routes/users/recaptcha.rs`
  (7de7769c000) landed first and covers `users#create`, `/register` and
  `ENV.captcha_site_key`. The copy this worker wrote was dropped, and the
  remaining pieces were moved onto that module:
  - `/enroll` renders the `g-recaptcha` widget under
    `self_registration_captcha?` (now `pub(crate)`), sets
    `@include_recaptcha` and fills `ACCOUNT.recaptcha_key`. This was a
    Fallback before.
  - A non-200 siteverify answer raises Rails' `RuntimeError` "Error
    connecting to recaptcha #<Net::HTTPNotFound:0x…>" instead of falling
    back.
  - The login page reads its keys with `vault::credential`.
- **Redis client errors** (`redis_client.rs`): redis-rb's
  `CannotConnectError` (DNS, timeout, refused, prelude EOF/timeout),
  `ConnectionError` and `TimeoutError`, with the causes that
  `ErrorReport` joins. Messages were captured from redis-rb 5.4 in the
  test container.
- **OAuth2 OOB page** (`oauth2_provider#auth` with `code`/`error`) for
  anyone. It runs the terms check, the career redirect, the anonymous or
  user shell, and the flash sweep.

## Shared changes

- `canvas_http::protect` (from the auth-oidc worker) runs LDAP binds
  under `Canvas.timeout_protection`.
- `misc::ensure_web_session_cookie` was removed upstream (687a8b1fde2),
  and the LDAP test actions no longer call it.
- `dynamodb::networking_message` is now a free function (SNS uses it).
- `inst_access::vault_over_http` was removed (no callers remain).
- `db::auth_push::insert_endpoint` takes an optional ARN.

## Gates

Gate 1 (both servers, HTTP plus a full DB row diff; non-admin, logged-out
and xhr cases included):

| Set | Cases | Result |
|---|---:|---|
| ldap_tests | 150 | 150 identical |
| ldap_logins | 23 | 23 identical (5 JIT cases) |
| sns (fakes) | 22 | 22 identical |
| sns_nocreds | 4 | 4 identical |
| recaptcha (fakes) | 17 | 17 identical |

The 3 non-admin HTML cases are sent on the LDAP account's own domain. On
another root's domain, the unauthorized page's account shell falls back
(`page/context.rs` "account outside the domain root", outside this area).

Gate 1 ran again after each rebase. The last run was on rust-port
802caa24250, which has the auth-oidc, users and shell-dashboard commits; the
results above are from that run. `_normandy_session` is set on the same 149
of 150 ldap_tests responses on both servers.

Gate 2 (slot 5, `both-modes.sh --only "external rust"`, the check-suite
examples of the 22 spec files whose traffic reaches the touched
controllers): 530 examples, 0 failures in rust mode. Rust mode was run
again on the final rebased binary: 530 examples, 0 failures, 1,550
requests served by Rust and 0 fallbacks. External mode had 1
failure, in `spec/selenium/people/users_spec.rb`, which passes with Rust;
it is not caused by this work. The Rust log showed 1,551 requests served by
Rust and 0 fallbacks.

Gate 4 (`gate4.sh`, one mutant with three mutations; each was caught):

- Drop the LDAP timeout stamp: `lg_slow` differs in
  `authentication_providers.last_timeout_failure`.
- Skip the reCAPTCHA hostname check: `cap signup otherhost` returns 200
  instead of 400.
- Never retry SNS: `flap-1` returns 500 instead of 200. This fake token
  was added because the retry was invisible when both attempts fail.
- A second mutant turns off JIT provisioning (`jit.patch`): 3
  `lg_jit` cases differ.

Write safety: `check.py` shows no new flags against HEAD, apart from one.
`sis_imports.rs` `create_guard` reports `check_sis_account() may fall
back`. It is armed by `run_parsed` at line 317, which HEAD already flags,
and the call runs before any write. Three annotations were added:

- `ldap_bind_result`'s timeout stamp: Rails' rerun meets the cutoff,
  stamps again and fails the bind the same way.
- Two `write-safety-reset:` markers on branches in `canvas_create_action`
  that the earlier LDAP writes can't reach.
- The `test_ldap_logins` body, which runs before the session write.

Fakes on the slot network (`rust/scripts/w25-auth-ldap/`):

- OpenLDAP with ldap, ldaps and StartTLS, a test CA, and a silent port for
  timeouts.
- A Python SNS Query API.
- An HTTPS siteverify answering as `www.google.com` from 198.18.5.0/24,
  because CanvasHttp refuses private addresses and accepts any
  certificate.

`FAKES=1 run.sh SET` mounts a `credentials.test.yml` with `sns_creds` and
`recaptcha_keys`.

## Fallback counts

Touched files: 52 before, 21 after. All crates: 752 at rust-port
c9a12603b94 (the SNS commit included), 731 with the rest of this work.

| File | Before | After |
|---|---:|---:|
| `routes/auth/providers.rs` | 12 | 3 (SAML metadata) |
| `routes/auth/login.rs` | 10 | 7 (outside this area) |
| `routes/auth/sns.rs` | 5 | 0 |
| `routes/auth/communication_channels.rs` | 5 | 0 |
| `routes/auth/login_pages.rs` | 6 | 5 |
| `routes/auth/oauth2.rs` | 4 | 2 |
| `routes/auth/redis_client.rs` | 3 | 0 |
| `routes/users/create.rs` | 3 | 2 |
| `routes/users/pages.rs` | 2 | 1 |
| `routes/courses/self_enroll.rs` | 2 | 1 |

No check-suite request was proxied before or after.

## Left

- **`client_credentials` grant** (`oauth2.rs`). Porting it needs:
  - the asymmetric JWT assertion (`JwtValidator`, the JWK-set fetch);
  - symmetric keys;
  - service-user InstAccess tokens;
  - `KeyStorage` signing.
- **OAuth2 confirm with a hard-deleted key** (`login_pages.rs`, 2 sites):
  - Rails writes `custom_csrf_token` to the session.
  - The view then raises a `DelegationError` whose message holds an
    object address.
- **Vault IAM auth** (`vault.rs`): Rails reads credentials at boot, so a
  failure stops Rails from booting rather than failing a request. This
  needs the AWS credential chain, STS signing and vault-ruby's
  `HTTPError` text.
- **`auth_provider_remote_metadata`** (`providers.rs`, 3 sites): SAML
  metadata, left to the SAML owner.
