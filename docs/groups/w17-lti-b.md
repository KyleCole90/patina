# w17 lti-b

Slot 7, 2026-12-04. Base `9eb42d0323f`. Log: `/scratch/wave17-leftovers/lti-b/LOG.md`.

## Count
The brief's grep (`lti N.N launch|lti developer key|ags line item|item_redirect
external tool|conference_selection_lti_placement|tool consumer profile`):
**93 before, 88 after.** The count understates the change: the AGS RecordInvalid
cases, manual developer keys and the AGS/NRPS launch claims were whole input
classes behind one site each.

## What changed
- `7df887ca43c` 1.1 launch (`launches.rs`, shared launch code):
  `opaque_identifier_for(user, context:)` saves `users.lti_context_id` when
  unset and otherwise uses the stored or past id. Rust only computed the HMAC,
  so a first launch left the users row different from Rails (found by `ir`).
- `462a7dc7102` 1.3 launches: AGS endpoint claim (scope = key scopes ∩
  `LTI_AGS_SCOPES`, `lineitems`, and on a resource link launch `lineitem`
  first, inserted right after `resource_link` as Ruby's instance-variable order
  does) and the NRPS claim, for the assignment, deep linking and report review
  launches. `notice_service_scope` became `service_scopes`.
- `5727e0a3cf9` tool consumer profile: ims-lti attribute order, JSON-LD keys
  last (the wave 16 `tcp` key-order DIFF).
- `da7caa5545f` AGS line item RecordInvalid: blank label, missing/blank/non-numeric
  `scoreMaximum` and (create) a blank assignment title answer Rails' 422
  `Api::Errors::Reporter.to_hash` body in validator order, no ErrorReport, no
  rows. The assignment validations the port doesn't run moved into
  `assignment_checks` and still fall back first.
- `b01be681981` developer keys: a registration's manual configuration
  (`lti_tool_configurations`) prints `tool_configuration` like Rails.
- `873f3e324b7` modules item_redirect for an external tool item: 401 (no read, unpublished)
  and 404 (another course's item) through `Fallback::unauthorized_at` /
  `not_found_at`.
- `f7360f8154c` `rust/scripts/lti-b/` gate 1 scripts (`common.sh NAME
  [SETUP]`, slot 7; sets `CANVAS_DB`, which `dbchanges.py` otherwise defaults
  to slot 3). A freshly reset slot DB has ids under 100, which the scripts'
  masking skips: bump the sequences first (see LOG.md).

## Gates
- Gate 1, slot 7, final binary: tcp 1/1, dk 4/4, agv (AGS validations) 12/12,
  ir 8/8, lt (1.3 assignment launch, keys with AGS+NRPS scopes, claims
  compared with their key order) 6/6, dls (deep linking, AGS+NRPS) 6/6. Logged
  out / not enrolled cases are proxied as before; all others Rust-served.
  lti-tail2 `ags` regression: only per-side ids inside version YAML and score
  float rounding differ (grading paths not touched; also on proxied cases).
- Gate 2, both modes, 0 failures in each: tool_consumer_profile_api 7,
  ims/tool_proxy_api 2, lti_api 2, lti_app_api 22, tool_proxy_api 10,
  developer_keys 13, external_tools_api 55, account_admin_developer_keys 24,
  assignments_external_tool 10, assignments_quiz_lti 2,
  context_modules_external_tools 4, context_modules_student 93,
  asset_processor 2, postmessage_listener 1, blueprint_external_tools 1.
  developer_keys files rerun on the final binary: 13 + 24, 0 failures.
- Gate 3: 1558 Rust-served, 5 proxied (all gate-1 logged-out cases).
- Gate 4 (`/scratch/cargo/w17-lti-b-neg`, `blank` error code mutated): agv
  4/12, exactly the 8 cases with a blank error differ.
- write-safety `check.py`: 0.

## Left, and why
- `conference_selection_lti_placement enabled` (8): a hidden SiteAdmin flag.
  Porting needs `WebConference.lti_types` (ContextToolFinder for the
  `conference_selection` placement, sorted) in require_config, the index
  page's conference_type_details, the API `lti_settings` key and
  `with_config_for`. Not started.
- 1.3 launches: custom fields with variable expansion, avatar, mentorship and
  SIS sourcedid claims, selection sizes, tag link_settings, line item
  creation on launch, infrastructure (`no lti_iss`, `no jwt key`).
- developer keys: overlays (`Lti::Overlay.apply_to`, federated/site admin
  lookup), IMS registrations with malformed message/placement JSON, LTI key
  update/destroy/binding writes (model callbacks).
- AGS: other assignment validations on create, resource link create, update
  of the primary line item (saves the assignment), destroy of it, hex /
  exponent scoreMaximum strings, submission_type extension.
- item_redirect: `display` param (other layouts), missing module rows.
