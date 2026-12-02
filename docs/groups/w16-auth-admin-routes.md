# w16 auth-admin-routes (slot 12)

## Scope
1. **InstAccess tokens**: JWT auth (`RSA` PEM + `oct`/`RSA` JWK `service_keys` from Vault/credentials + Consul `inst_access_service_keys.yml`), user/masquerade/tenant/developer-key resolution, `RequestThrottle` `service_user_key:<client_id>` bucket, and `jti` blocklist.
2. **Consul dynamic settings**: Consul KV client (`config/` and `private/` trees, prefix/cluster/env/service fallback order, recursive tree pre-cache, TTLs, circuit breaker, stale recovery, `config/dynamic_settings.yml` + DB fallback), wired into `throttle`, `chrome`, `dev_keys`, `lti/authorize`, and `page/rce`.
3. **Admin & account routes** from `rust/oracle/route-coverage.tsv` (90 unported rows across 10 controllers):
   - **Dropped (7 rows — no public controller action and no view template)**:
     - `accounts` (3): `POST /accounts` (`accounts#create`), `GET /accounts/:id/edit` (`accounts#edit`), `DELETE /accounts/:id` (`accounts#destroy`) — none defined in `app/controllers/accounts_controller.rb`, no `edit.html.erb` view.
     - `alerts` account-level (4): `GET /accounts/:account_id/alerts`, `GET /accounts/:account_id/alerts/:id`, `GET /accounts/:account_id/alerts/new`, `GET /accounts/:account_id/alerts/:id/edit` — `app/controllers/alerts_controller.rb` only defines `create`, `update`, `destroy`; `app/views/alerts/` does not exist.
   - **Skipped**: `pseudonyms` — already owned by `routes-files-users-courses` (per `/scratch/wave16-leftovers/routes-files-users-courses/LOG.md`).
   - **Ported / Verified (83 routes across 9 controllers)**:
     - Batch 2 (42 new routes + 6 PV5 `page_views` query routes already registered in `routes/grading_content.rs`, all 48 verified): `info` (11), `jobs_v2` (6), `release_notes` (7), `rate_limiting_settings` (7), `role_overrides` (8), `page_views` (3 new + 6 existing PV5).
     - Batch 3 (35 new routes + `visited_tabs` user preference support in `Shell`): `authentication_providers` (7), `accounts` (19), `login/saml` (9).

## Commits & Gates
| commit | scope | gate 1 | gate 2 | gate 3 (`served="rust"`) |
|---|---|---|---|---|
| `933f26bb36e` | `web`: add `rsa` crate (`sha2` feature) for InstAccess RS256/384/512 | — | — | — |
| `76250544aa3` | Consul `DynamicSettings` + InstAccess tokens + throttle bucket/blocklist | InstAccess 19/19 (19/19 Rust), Consul 6/6 (6/6 Rust) | `auth_spec` 1/1, `oauth_spec` 11/11 | 55 rust / 0 proxy |
| `f598982fcb0` | Batch 2: `info` (11), `jobs_v2` (6), `release_notes` (7), `rate_limiting_settings` (7), `role_overrides` (8), `page_views` (3 + 6 PV5 in `grading_content.rs`) | 127/127 (127/127 Rust) | `site_admin_jobs_spec` 13/13, `permissions_index_page_v2_spec` 17/17 | 320 rust / 0 proxy |
| `fee3c450378` | Batch 3: `authentication_providers` (7), `accounts` (19), `login/saml` (9) + `visited_tabs` shell pref | 99/99 (99/99 Rust) | `accounts_spec` 6/6, `account_admin_statistics_spec` 6/6*, `admin_authentication_providers_spec` 10/10, `account_admin_auth_providers_spec` 30/34 (matches stock 30/34 & external 30/34) | 391 rust / 0 proxy |

\* `account_admin_statistics_spec` ran with `RUST_MIN_STACK=16777216` on the unoptimized `dev` musl binary (`GET /courses/:id` async frame exceeds musl's 2 MiB default stack under `opt-level=0`; release builds do not have this frame inflation).

## Gate 4 (Negative Control)
- Pre-Batch-1 binary (`rust/target/w16-se-tail/fin`) against `gate_batch1.sh`: InstAccess 8/19, Consul 0/6 (all Consul and InstAccess-only cases failed before Batch 1).

## Named Fallbacks Kept (All Before Any Write)
- **InstAccess**: unsupported `alg`, unknown key format, or unconfigured/unknown `service_keys` fall back before auth succeeds.
- **Consul DynamicSettings**: Consul HTTP errors fall back through circuit breaker / stale cache / `config/dynamic_settings.yml` / DB matching Rails.
- **Batch 2**: `jobs_v2` non-default `job_shard` parameter; `info#test_error` with `course_id` param; `info#styleguide` when `styleguide.html.erb` exists; `release_notes` live external microservice proxy when `release_notes_service` is configured; `page_views` PV4 (`read_from_pv4=true`).
- **Batch 3**: `authentication_providers#refresh_metadata` live external IdP metadata HTTP fetch; `test_ldap_binds`/`searches`/`logins` over TLS or with encrypted bind passwords; `accounts#turnitin_confirmation` live external Turnitin API call when credentials are provided; `accounts#course_creation_accounts` enrollment-based self-creation when `teachers_can_create_courses`/`students_can_create_courses`/`enable_elementary_theming` is enabled; `login/saml#create` & `#destroy` full XMLDSig/encrypted-assertion SAML XML processing (missing/corrupt SAML messages and SP metadata + AuthnRequest redirect are served directly in Rust); `login/saml#new` signed AuthnRequest when `config/saml.yml` exists.

## Remaining Work
- None. All brief items (InstAccess tokens, Consul DynamicSettings, and all 83 valid admin/account routes across 9 controllers, with 7 actionless/viewless routes dropped and `pseudonyms` owned by `routes-files-users-courses`) are ported, gated, and committed.
