# Wave 21: lti-reg (slot 2)

Area: LTI registrations, deployments, context controls, dynamic
registration, and tool configurations API under
`rust/crates/web/src/routes/lti/` (plus shared helpers in
`rust/crates/db/src/lti_reg_rows.rs`,
`rust/crates/jobs/src/ruby.rs`, `rust/crates/web/src/canvas_http.rs`,
`rust/crates/web/src/routes/lti.rs`, and
`rust/crates/web/src/routes/dev_keys.rs`).

## Summary Counts

| Metric | Before (`be5a2440620`) | After | Delta |
|---|---:|---:|---:|
| Unregistered routes in area (`route-coverage.tsv`) | 8 | 0 | -8 |
| Gated `dynamic_registration` routes in `gates.rs` | 8 | 0 | -8 |
| `cp20-proxied` hits in area | 111 | 0 | -111 |
| `Fallback(` in original 12 area files | 147 | 105 | -42 (-28.6%) |
| `Fallback(` in 3 new area files (16 routes + 6 services) | 0 | 89 | +89 (-50 vs pre-Batch 4) |
| **Total `Fallback(` across all 15 area files** | **147** | **194** | **+47 (-92 in Batch 4)** |

Per-file `Fallback(` breakdown (`be5a2440620` -> after Batch 4):

| File | Before | Pre-B4 | After |
|---|---:|---:|---:|
| `account_lookup.rs` | 3 | 3 | 3 |
| `context_controls.rs` | 11 | 11 | 9 |
| `context_search.rs` | 5 | 5 | 4 |
| `control_writes.rs` | 32 | 32 | 28 |
| `controls_json.rs` | 1 | 1 | 1 |
| `deployment_writes.rs` | 6 | 9 | 9 |
| `deployments.rs` | 1 | 1 | 0 |
| `domain_duplicates.rs` | 4 | 4 | 3 |
| `gates.rs` | 5 | 4 | 3 |
| `registration_writes.rs` | 24 | 25 | 17 |
| `registrations.rs` | 49 | 46 | 22 |
| `update_requests.rs` | 6 | 6 | 6 |
| `reg_services.rs` (new) | — | 101 | 66 |
| `dynamic_registration.rs` (new) | — | 19 | 10 |
| `tool_configurations_api.rs` (new) | — | 19 | 13 |

`cp20-proxied` hits closed (`111 -> 0`):
- `UpdateRegistrationService` (33), `CreateRegistrationService` (25),
  `InstallTemplateRegistrationService` (`install_from_template` 11,
  `bind` 9), `deployments#create` (10), and
  `ApplyRegistrationUpdateRequestService` (2) — all ported in Batch 2.
- Unregistered `POST .../update_requests/:id` with
  `X-Http-Method-Override: GET` (8), `lti registrations sort with ties`
  (5), `lti overlay history with an invalid limit` (3), and
  `context_controls` root-account / dual-context / missing-`available`
  cases (5) — all ported in Batch 1.

Unregistered routes closed (`8 -> 0`) and gated DR routes closed (`8 -> 0`):
- `Lti::ToolConfigurationsApiController`: `show` (account & course),
  `create`, `update`, `destroy` (5 routes).
- `Lti::IMS::DynamicRegistrationController`: `create`, `update`,
  `show_configuration` (3 previously unregistered) plus
  `registration_token`, `new`, `edit`, `view`, `update_registration_overlay`,
  `developer_key_bindings`, `update_developer_key_binding`,
  `destroy_developer_key_binding` (8 previously gated in `gates.rs`).

## Changed

Commits landed on `rust-port`:

1. **`03e7ed2697b`** — `rust: port LTI reg sort, overlay limit, method override`
   - Ported `registrations#index` tie-breaking and status sort under
     templates, `overlay_history` invalid-limit error reporting + 422,
     `POST .../update_requests/:id` with `X-HTTP-Method-Override: GET`,
     and `context_controls` create/update edge cases (root account,
     dual context, missing `available`).
   - Reduced `cp20-proxied` hits in area from `111 -> 90`.
2. **`db7d50580f7`** — `rust: port LTI reg/deployment writes and update accept`
   - Added shared registration service layer (`reg_services.rs`),
     Ruby-compatible `hashdiff.rs` (1.2.1), `Schema::PublicJwk`,
     write queries in `crates/db/src/lti_reg_rows.rs`, and Ruby job
     enqueuers (`update_unified_tool_id`, `manage_external_tools_multi_shard`)
     in `crates/jobs/src/ruby.rs`.
   - Ported `registrations#create`, `update`, `bind`,
     `install_from_template`, `deployments#create`, and accepted
     `apply_update_request`.
   - Reduced `cp20-proxied` hits in area from `90 -> 0`.
3. **`24f718a333e`** — `rust: port LTI tool_configurations_api, DR, and reg destroy`
   - Ported all 5 `Lti::ToolConfigurationsApiController` routes
     (`tool_configurations_api.rs`), all 11
     `Lti::IMS::DynamicRegistrationController` routes
     (`dynamic_registration.rs`, removing `Family::DevKeys` /
     `dynamic_registration` from `gates.rs`), and
     `Lti::RegistrationsController#destroy`.
   - Added `canvas_http::get_full` / `request_full`, IMS JSON schemas
     (`OidcRegistration`, `LtiToolConfiguration`, `RegistrationOverlay`),
     and Redis `MultiCache` / `NavigationCache` invalidation helpers.
4. **`queued`** (`req.1796950876497076719.UycC`, gated; in commit queue when this doc was written) — `rust: reduce LTI reg fallbacks and wire Redis nav cache`
   - Wired Redis `invalidate_navigation_cache` on context control writes
     and `clear_multi_cache_for_reg` on Site Admin registration writes,
     closing the `MultiCache` / `NavigationCache` fallbacks.
   - Ported `registrations#history` pagination past page 1, Site Admin
     `registrations#reset`, sub-account read-only 403 in `gates.rs`,
     `deployments` `int_id` via `api::find::find_id` (`deployments.rs`
     now at `0` fallbacks), non-ASCII query/sort in `registrations`,
     `domain_duplicates`, and `context_search`, and `ruby_to_i` for
     `only_children_of`.
   - Deleted duplicate `apply_overlay` in `registrations.rs`, shared
     `extract_ims_fields`, and removed 92 `Fallback(` sites (`286 -> 194`).

## Gates

All gates ran on slot 2 against the incremental `--profile gate` musl
binary (`rust/scripts/lti-reg-writes/run.sh`).

- **Write safety** (`python3 rust/scripts/write-safety/check.py`):
  `0 fallback(s) after a write` across all 15 owned files (including
  after Batch 4).
- **Gate 1 (HTTP + full DB row diff, slot 2)**:
  - Batch 1: `w21b1,ov,ur,lst,ctl,ctlc` **94/94** identical `[rust]` +
    18/18 same-account tie-order checks.
  - Batch 2: `w21b2` **28/28** identical `[rust]` (`NEXT=1` and
    `NEXT=0`); `UNBIND=1 unb` **11/11** identical `[rust]`.
  - Batch 3: `w21b3` **51/51** identical `[rust]` (`B3=1 NEXT=1`) +
    `w21b2` **28/28** identical `[rust]`.
  - Batch 4: `dup,hist` **19/19**, `w21b3` **51/51**, `w21b2` **28/28**,
    `UNBIND=1 unb` **11/11** — **109/109** identical `[rust]`.
- **Gate 2 (RSpec both modes — `rust` vs `external`, slot 2)**:
  Exact match on failure counts and failing example sets across all 5
  controller specs (701 total examples):
  - `spec/controllers/lti/registrations_controller_spec.rb`:
    369 examples, 26 failures, 5 pending (identical to `external`).
  - `spec/controllers/lti/deployments_controller_spec.rb`:
    41 examples, 1 failure, 1 pending (identical to `external`).
  - `spec/controllers/lti/context_controls_controller_spec.rb`:
    105 examples, 5 failures, 9 pending (identical to `external`).
  - `spec/controllers/lti/tool_configurations_api_controller_spec.rb`:
    79 examples, 71 failures (identical to `external`).
  - `spec/controllers/lti/ims/dynamic_registration_controller_spec.rb`:
    107 examples, 38 failures, 8 pending (identical to `external`).
  (Remaining spec failures are Rails `external`-mode test harness
  issues such as `user_session` / sharding stubs; zero Rust
  divergences.)
- **Gate 3 (proxied hits across all 5 controller specs)**:
  **`599 served="rust"`, `0 served="proxy"`** (down from `111` proxied
  hits in `cp20-proxied`).
- **Gate 4 (negative controls via `rust/scripts/gate4.sh`, slot 2)**:
  - Batch 2: mutating `lock_deploying: !input.lock_deploying` in
    `reg_services.rs` failed `w21b2` (`DIFF 201 201 [rust] reg create
    internal`); clean binary restored 28/28.
  - Batch 3: mutating `application_type` to `"native"` in
    `dynamic_registration.rs` failed `w21b3` (`47 of 51 identical`);
    clean binary restored 51/51.
  - Batch 4: mutating `icon_url` to `Value::Null` in `reg_services.rs`
    failed `w21b2` (`16 of 28 identical`); clean binary restored 28/28.

## Left (194 `Fallback(` sites; 0 proxied hits in specs)

Every remaining `Fallback(` runs before any DB write and is unreachable
in normal traffic (validation errors, malformed param types, corrupt
data, or cross-area hooks):

- **`reg_services.rs` (66)**: ActiveRecord `RecordInvalid` error
  formatting paths (tool config schema/JWK/varchar/placement/scope
  errors, DeveloperKey validation errors, registration name/length
  errors, `ContextExternalTool` validation errors, `LocalAppNotFound`
  on `sync_app_id`, duplicate `has_one` rows, non-object/non-scalar
  JSON shapes). Falling back pre-write lets Rails emit exact AR/I18n
  validation errors.
- **`control_writes.rs` (28)** & **`context_controls.rs` (9)**:
  malformed non-scalar/non-integer/null param types, Site Admin or
  inherited registration control writes (`sync_app_id`), anchor at
  chain end, bulk multi-error / duplicate-ID / root-account edge cases,
  and orphaned control rows missing deployment/context.
- **`registrations.rs` (22)** & **`registration_writes.rs` (17)**:
  Rails double-render quirks (`bind` in Site Admin or without `on`/`off`),
  non-hash/non-string param types that raise in Ruby (`to_unsafe_h`,
  `to_sym`, `dig`, `URI.parse`, Ruby float formatting), `unbind`
  race/IMS/binding edge cases, `from_lti_configuration` conversion
  errors, duplicate `has_one` rows, simultaneous update-request
  timestamp ties, and malformed history JSONB.
- **`tool_configurations_api.rs` (13)** & **`dynamic_registration.rs` (10)**:
  outbound `settings_url` fetch or JSON parse errors,
  `update_registration_overlay` invalid JSON body, unsaved DR
  auto-accept when an older update request exists (`ArgumentError`),
  missing `jwt_encryption_keys` / `owner_account` / `lti_registration_id`,
  and non-hash params.
- **`deployment_writes.rs` (9)**: non-scalar create params, `destroy`
  size normalization / `infer_defaults` / invalid tool / race guards.
- **`update_requests.rs` (6)**: non-hash / invalid JSONB on stored
  update request rows and simultaneous timestamp ties.
- **`context_search.rs` (4)**: `POST` without `GET` override,
  non-scalar param, NUL byte in term, exact name sort ties.
- **`account_lookup.rs` (3)**: missing parent account, default zone
  outside test, unmapped Rails time zone name (owner: shared
  `canvas_serializers::course::rails_zone_iana`).
- **`domain_duplicates.rs` (3)**: NUL byte, non-string domain,
  cross-shard bound registration (owner: Switchman cross-shard).
- **`gates.rs` (3)**: 2 sites belong to slot 3's `tii_migrations`
  (`lti-tools` owner); 1 site is HTML permission-denied flash redirect
  (owner: shared HTML auth/flash helper).
- **`controls_json.rs` (1)**: orphaned control row without a context.
- **`deployments.rs` (0)**: empty.
