# Wave 22: LTI registrations and services (lti-reg)

Slot 2. Area: `rust/crates/web/src/routes/lti/{registrations, registration_writes,
deployment_writes, context_controls, control_writes, controls_json,
dynamic_registration, tool_configurations_api, account_lookup, context_search,
update_requests, reg_services, ims_services, ims_services/ims_model}.rs`.

## Counts

| | Before (e132e0b48a8) | After |
|---|---|---|
| `Fallback(` in the area | 250 | 131 |
| Proxied in the area, cp21 check suite | 0 | 0 |

Unregistered routes in the area at cp21: none.

## What changed

- `3789b8181e6` lti: answer reg and control edge cases as Rails (20
  files, including `gate1.py` sets `w22c,w22r,w22k,w22m,w22u,w22b`).
- This report.

### Model validations answer as Rails (`RecordInvalid`, 422)

Registration create and update, `tool_configurations_api` create and
update, template install and update-request apply now answer the 422 that
`Api::Errors::Reporter` renders for `RecordInvalid`, in Rails' order:

- `Lti::Registration`: field lengths, blank name, the template checks.
- `DeveloperKey`: scopes, URL and URI formats, the public JWK, `lti_key`.
- `Lti::ToolConfiguration`: the JWK, the internal configuration schema,
  placement message types, `oidc_initiation_urls`.
- `Lti::Overlay` data.
- The history entry's comment length. It fails only when there is a diff.
  Control writes fail after their write (update: 422, delete: the first
  render stays) or inside the transaction (create: `{"errors":[]}`, bulk:
  422), as Rails does.

`reg_services::Invalid` holds the errors; `base` renders a null field.
Varchar overflows are left to the database. Its `ValueTooLong` inside the
transaction is Rails' 500 too.

### Ruby raises before a write

Odd param shapes raise what Ruby raises (`Fallback::no_method_on`,
`nil_method`, `raised`), each checked against Rails first:

- `include`, `page`, `limit`, `query`, `only_children_of`, `search_term`,
  `url`, `tool_configuration`, `settings`.
- Non-hash bulk items: TypeError, or NoMethodError for booleans.
- `for_subaccount_id` or `for_course_id` lists: NoMethodError
  `root_account_id` for Array.
- NUL bytes that `quote` refuses.
- The outdated update request: ArgumentError.

### Rails' own answers where Rust guessed

- `validate_list_params`: a second bad param keeps the first 422 and logs
  the `DoubleRenderError` report. Rust used to render both errors.
  `controls/bulk` does the same.
- Sort and search: `to_s` of a list or hash; Ruby's ASCII-only `split`
  and context-free `downcase` (no final sigma).
- `context_search`: the same `ORDER BY name LIMIT 20` as Rails, so ties
  resolve alike (it used to fall back on any tie). `strip` takes NULs,
  `present?` is Unicode-aware, and a POST without the override is
  Rails' routing 404.
- `account_lookup`: `default_time_zone` is the root account's, then
  `America/Denver`, through `time_parse`. Rust used to walk the parent
  chain to UTC.
- `show_by_utid`: one `find_by` per table, with `LIMIT 1` as Rails.
- Context control `available` of a list, hash or float is nil. The UPDATE
  hits Postgres' `NotNullViolation`, reported as Rails reports it.
- `deployments#create` `available` uses `Param::ar_bool`. Context-control
  comments cast to the string column like ActiveModel does.
- Tool configuration string columns cast any value, and array columns
  cast their scalar elements.
- `lti_registration` reads in any state where Rails' association does
  (`tool_configurations_api#show`).
- Foreign keys and Site Admin's existence become `RowNotFound` rather than
  a fallback. Races where a row vanishes read as Rails' later query would.
- `registrations#update` stores `params[:comment]&.to_s` (a list is its
  `inspect`); applying an update request casts the comment as the string
  column does.
- The create reply keeps the request's key order for `public_jwk`,
  `custom_fields`, `launch_settings` and `oidc_initiation_urls`, because
  Rails renders the saved model's in-memory hashes rather than jsonb.

Shared edits: `ruby_uri::validate_url_any_scheme` (CanvasHttp with
`allowed_schemes: nil`); `rescue::DOUBLE_RENDER` (moved from
`courses/w16_b2.rs`); `api::error_report::ruby_str` now escapes as Ruby
3.4 `String#inspect` does (`\u0000`, `\a`, `\e`, `\#{`), and
`inspect_form` parses Rack's `name[][key]` arrays of hashes;
`lti_gates_rows::{utid_registration,
set_control_available(Option)}`; `lti_reg_rows::most_recent_update_request`.

## Gates

All gates ran on slot 2 against the `--profile gate` musl binary.

- **Write safety** (`rust/scripts/write-safety/check.py`): no fallback
  after a write in the area. The 3 hits are the pre-existing ones in
  `bookmarks.rs`.
- **Gate 1** (`rust/scripts/lti-reg-writes/run.sh`, HTTP plus a full DB
  row diff, admin, teacher and logged-out cases):
  - New sets `w22c,w22r,w22k,w22m,w22u,w22b`: 120/126 identical. The 6
    left differ Rails-vs-Rails too: the `NotNullViolation` DETAIL names a
    row id the run creates (`k22 ctl update available list/float`, and the
    proxied `b22 available null/blank`, `b22 account 5abc/float`).
  - Regression sets: `w21b1,ov,ur,lst,ctl,ctlc` 94/94,
    `dup,hist,val,werr,dep` 86/86, `NEXT=1 w21b2` 28/28,
    `B3=1 NEXT=1 w21b3` 51/51, `UNBIND=1 unb` 11/11.
- **Gate 2** (`both-modes.sh --only "external rust"`, the check-suite
  examples of `lti_app_api_spec`, `developer_keys_spec` and
  `external_tools_api_spec`): 90 examples, 0 failures in both modes.
- **Gate 4** (`rust/scripts/gate4.sh`): a mutant that changes the
  `invalid_sort` message fails `ONLY='list sort' run.sh w22r` (0 of 2
  identical). Both cases match on the real binary.

## Left, and why

131 `Fallback(` sites remain. None is proxied in the check suite.

- `ims_services` (40) and `ims_model` (23), owner lti-reg: LTI 2 services
  over the ims-lti gem's objects and stored YAML. Most are dispatch
  patterns for tool proxies that the check suite never sends.
- `control_writes` (23): bulk and create shapes Rails answers through
  `permit` dropping non-scalars, null keys, and `5abc` or float ids whose
  `NotNullViolation` DETAIL names a row id (ungateable byte for byte).
- `reg_services` (16): URL validation detail from `URI.parse` (the port
  lacks the error class), Ruby `Float#to_s` of params versus jsonb,
  `JSON.parse` messages for overlays and `settings_url` (json 2.19's
  format), a body over 16 MB, empty `jwt_encryption_keys`, the redis
  nonce, template installs whose developer key is missing, and
  `sync_app_id`'s `LocalAppNotFound`.
- `registration_writes` (10): bind double renders in Site Admin or with a
  bad `workflow_state` (the service may already have written), unbind
  races, and `save!` deviations.
- `deployment_writes` (5): destroy's `infer_defaults` runs through the
  `ContextExternalTool` model (owner: lti-tools).
- `registrations` (3), `update_requests` (3), `context_controls` (3):
  corrupt stored data only (duplicate `has_one` rows, history controls
  stored as an array, odd update-request shapes), plus Site Admin and
  `sync_app_id` control paths.
- `dynamic_registration` (3), `tool_configurations_api` (2): non-object
  `launch_settings`, `placements` or `oidc_initiation_urls` in a patch,
  which the typed configuration structs can't hold.
- `ruby_uri` (owner: shared): non-ASCII URLs stay `Unported`.
