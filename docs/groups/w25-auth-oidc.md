# Wave 25: auth-oidc (OIDC, CAS, OTP, pseudonyms)

Slot 4. Area: the OIDC, CAS, OTP and pseudonyms parts of `routes/auth/**`.
SAML belongs to the slot 1 worker, so `saml.rs`, `saml_login.rs` and the
xmlsec code were not changed.

## Commits

- `9961ef89cea` auth: serve OIDC JIT, federated attrs and CAS in Rust
- `86593a8293d` scripts: wave 25 auth-oidc gate 1 cases

## Counts

`Fallback(` sites in the area files (cp24 HEAD `c920e64973f` → now):

| File | Before | After |
|------|-------:|------:|
| `oidc.rs` | 41 | 2 |
| `oidc_login.rs` | 9 | 3 |
| `cas.rs` | 8 | 0 |
| `otp.rs` | 2 | 0 |
| `otp_extra.rs` | 5 | 0 |
| `pseudonyms.rs` | 7 | 7 |
| **Total** | **72** | **12** |

The new files (`federated.rs`, `oidc_jwks.rs`, `aac_debug.rs`) have no
`Fallback(` sites. `page/shell.rs` lost 2 more because `english_only`
had no callers left and was deleted.

Proxied requests: cp24 recorded 26 proxied requests in this area, all
"oidc jit provisioning" from `openid_connect_controller_spec` (outside
the check suite). In the gate 2 rerun, the Rust server logged 288
requests, including 120 from that spec, and proxied 0 of them.

## What changed

- **OIDC JIT provisioning and federated attributes** (new `federated.rs`
  with new `db/auth_federated_rows.rs`):
  - Ports `provision_user` and `apply_federated_attributes`: name,
    display_name, sortable_name, given_name/surname, email (new, activated
    or autoconfirmed channels), locale (subtag stripping), time_zone,
    sis_user_id and integration_id, and admin_roles (add, reactivate or
    delete account users).
  - Ports `User#infer_defaults` for mid-request saves: when an account
    user or channel save makes the new user save early, the final save
    recalculates `sortable_name` from there.
  - Matches Rails' rows: `stuck_sis_fields`, `preferences` written as
    `{}` after an account user save, `login_count` 2, the
    `update_root_account_ids` job for each root association created, and
    the confirmation message staged.
  - CAS uses the same code.
- **OIDC** (`oidc.rs`, `oidc_login.rs`, new `oidc_jwks.rs`, new
  `aac_debug.rs`):
  - JWKS verification (RSA, ES256/384) with a key refetch.
  - `Canvas.timeout_protection`: cutoffs and the timeout counter in Redis.
  - `AacDebug` debugging keys.
  - Logged-in callbacks.
  - The `post_login_redirect` claim with a session token for another
    host.
  - `iss` lookup (list or Hash).
  - Retries, auth method variants, and odd provider URLs (no scheme,
    query, port 80, relative, bad).
- **CAS** (`cas.rs`):
  - rubycas-client's URL building (trailing slash, merged query, bad
    base URL).
  - Timeout protection, AacDebug messages, extra attributes (CAS 2/3
    `cas:attributes`, name/value form), and JIT and federated
    attributes.
  - Rails' errors: CAS 1.0 with federated attributes raises
    `NoMethodError`; JIT without a user is a 422.
- **OTP and extras** (`otp.rs`, `otp_extra.rs`):
  - CSRF failures answer with Rails' invalid-authenticity page.
  - `external_auth_observers#redirect_login` valid case: the session
    commit raises `TypeError: can't dump IO` outside the controller, so
    the 500 page is ShowExceptions' GET `/500` with no cookies.
  - `login/oauth/callback`: known STI types are 404. An unknown type
    raises `ActiveRecord::SubclassNotFound`.

## Shared-layer changes

- `api/mod.rs`: `Fallback::INVALID_AUTHENTICITY`.
- `canvas_http.rs`: `protect()`/`Protected` (`Canvas.timeout_protection`)
  and `ruby_to_f`.
- `ruby_uri.rs`: `parse()` returning `Parsed` (Ruby `URI.parse` parts).
- `login_success.rs`:
  - `redirect_back_or_default` now redirects to `session[:return_to]` as
    stored, as Rails does. Before, it ran `clean_return_to` again, which
    rewrote another host's URL (the OIDC `post_login_redirect` with a
    session token) onto the request host.
  - Every value stored elsewhere was already cleaned, so other flows
    don't change.
  - It also passes the current pseudonym as the MFA hint.
- `login.rs`: `mfa_required_at_login` takes `current_pseudonym`.
- `db/auth_rows.rs`: `update_auth_provider_settings`.
- `page/shell.rs`: removed the unused `english_only`.
- `oidc.rs` keeps the old sync `set_return_to_from_provider` for
  `saml_login.rs`. The async `set_return_to` is the full Rails version
  (`Account.find_by_domain`, session token). SAML could switch to it.

## Gates

- **Gate 1:** Rails vs Rust (HTTP + full DB row diff + Redis keys). The
  fake IdP is `w25-idp-4` (`rust/scripts/w25-auth-oidc/idp.py`).

  | Set | Identical |
  |-----|-----------|
  | `w24_oidc` | 40 of 40 |
  | `w24_cas` | 20 of 21 |
  | `oidc_edges` | 55 of 55 |
  | `jit` | 11 of 11 |
  | `cas_edges` | 28 of 29 |
  | `logged_in` | 3 of 3 |
  | `otp_extra` | 3 of 4 |

  Allowed diffs:
  - Malformed CAS XML (`w24_cas`, `cas_edges`): the ErrorReport text is
    roxmltree's parse message, not REXML's. This is the known w24
    divergence.
  - `eao valid` (`otp_extra`): ErrorReport `meta_headers`. Rails records
    per-request timings there (`b=`, `m=`, `u=`, `rlr=`) that differ on
    every Rails run.
- **Gate 2:** both-modes on slot 4.

  | File | External | Rust |
  |------|----------|------|
  | `auth_spec` (34 check-suite ids) | 34/34 | 34/34 |
  | `openid_connect_controller_spec` | 28 fail | 28 fail |
  | `otp_page_spec` | 4 fail | 4 fail |

  The openid and OTP page failure lists are the same in both modes. They
  fail with Rails alone: the specs stub HTTP in-process and assert
  `render_template`/`assigns`. 0 requests proxied.
- **Gate 4:** `rust/scripts/gate4.sh` with `display_name`
  not assigned in `federated.rs`. The `jit` set dropped to 5 of 11 (6
  `short_name` and `stuck_sis_fields` diffs), and the tree was
  reverted. A first mutation (the `name` attribute) stayed 11 of 11
  because no gate provider maps `name`, so it proved nothing and was
  replaced.
- **Write safety:**
  - `check.py` flags 8 new sites. All 8 are the same `run_web`
    heuristic that already flags `destroy_mfa`: the `run_web(...)` line
    arms the function, but no write precedes these fallbacks (the
    `oauth1_callback` lookups and the `backchannel_logout`
    `provider_settings`).
  - Every error after a real write is `Fallback::after_write`.

## What's left, and why

- `oidc.rs`:
  - "oidc authorize_url query with nested keys": the oauth2 gem's nested
    query encoding. No spec or real provider uses it.
  - "oauth2 callback for google, microsoft, clever or another OAuth2
    provider": each needs its own provider port.
- `oidc_login.rs`:
  - "oidc jwks key type": P-521 and Ed25519 keys (RSA and P-256/384 are
    served).
  - "oidc unique_id hash claim" and "oidc float claim in the session":
    500s after the write (`after_write`), not proxies. They need Ruby's
    Hash/Float inspect in the session.
- `pseudonyms.rs` (7): no spec in the check suite reaches them, and
  cp24 proxied none. They are HTML error pages, the web password change,
  custom password dictionary attachments, and non-session update and
  destroy. I left them for an owner of the pseudonyms page.
- Not checked: banned email domains (`Pseudonym` email validation) in
  federated email creation. Rails would skip a banned address.
- The confirmation message for a new federated email is staged with no
  login. Rails passes none either.

## Cost

| Item | Amount |
|------|--------|
| Wall time | about 8 h (04:15 to 12:20 UTC). Most of it was waiting on the build queue and the commit guard |
| Gate builds | 1 cold, 6 incremental, and 4 for the two gate 4 runs |
| Spec runs | 3 both-modes runs (the first two hit seeded-DB and full-file noise) |
| Model | Opus, medium |
