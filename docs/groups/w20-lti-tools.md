# Wave 20: lti-tools (slot 3)

Area: `routes/lti` outside lti-reg's files (launches, external tools, AGS,
NRPS, deep linking, asset processors, tool configurations) and
`routes/dev_keys`.

## Commits

- 3eb615d249e page: `active_path?` off on account tool pages. Shared layout
  flag `Page::account_external_tool`: under `external_tools` with an account
  `@context` Rails marks no global nav item active and uses the generic menu
  toggle and nav labels.
- de941998e14 db: `send_comment_to_stream` (a new `SubmissionComment`'s
  stream item, sharing the submission callback's `generate_all`),
  `log_asset_user_access_in` (context type), the no-points comment helpers.
- 768c6f5969e lti: now served by Rust:
  - `GET /courses/:id/external_tools/retrieve` (LTI 1.1)
  - `GET /accounts/:id/external_tools/:id` (HTML show)
  - `GET /users/:id/external_tools/:id` (user_navigation)
  - `GET /deep_linking_cancel`, `POST /test/mock_lti/ui`,
    `GET /test/mock_lti/jwks`, the mock_lti login with no developer key
  - `create_tool_with_verification` when no App Center plugin is set
  - grade passback with no points possible (comment, participation,
    stream item, comment count)
  - an assignment whose tool tag matches no tool: Rails' flash redirect,
    still logging the assignment's asset access
  - `$Canvas.api.domain` is `HostUrl.default_host`, not the request host
    (affected every public 1.1 launch).
  Gate 1 harness: `rust/scripts/lti-tools/` (28 cases, refused and
  logged-out users, full DB diff).

## Gates

- Gate 1: 28/28 identical (`SLOT=3 rust/scripts/lti-tools/run.sh launch`).
  Grade passback (`rust/scripts/lti-hits/gp_gate.sh`): the no-points case
  matches; the remaining diffs in that harness are id masking between its
  two worlds and show on proxied cases too.
- Gate 2 (external vs rust, slot 3): same failing examples in
  integration/external_tools_spec, integration/external_tools_controller_spec,
  apis/lti/ims/tool_setting_api_spec, apis/v1/external_tools_api_spec,
  selenium/lti/ims/asset_processor_spec; controllers/lti_api_controllers_spec
  rust 2 failures vs external 3 (the nonce example fails only external).
- Gate 4: a mutation of the `create_tool_with_verification` error `type`
  made 3 of 5 cases differ.
- write-safety/check.py: 0 fallbacks after a write.

## Counts

- `Fallback(` in the area's files: 526 before, 567 after. The new handlers
  replace whole unregistered or proxied routes and carry guards for the cases
  they leave to Rails (1.3 launches, custom variable expansion, environment
  overrides, complex params, avatars, SIS ids, mentor role scope).
  Repo: 6,888 at b6cc6d6f42a, 6,929 with these changes.
- cp19 proxied hits in the area: 17 before. Ported reasons account for 7
  (no points 2, account launch 1, user tool 1, retrieve 1, no matching tool 1,
  mock_lti login 1). `create_tool_with_verification` (4) is served unless the
  spec sets up the App Center plugin; not re-measured with a check-suite run.
  Estimated after: 6 to 10.

## Left, and why

- `global_navigation current page`: any account tool with a
  global_navigation placement sends every page to Rails from the layout
  (accounts-shell's site), so the global_navigation account show path is
  ported but not gateable yet.
- Logged-out retrieve: the shared Shell's "page without a login".
- AGS scores content items / reset-or-preserve (3 hits): need Submission
  save callbacks and file preflight.
- grade_passback XML declaration and sanitizer text (2 hits): Nokogiri and
  Sanitize parity.
- lti custom variable expansion (1 hit): the expander.
- Unregistered routes not started: tool_configurations_api (show, create,
  update, destroy), account_external_tools create/destroy,
  deep_linking_response for courses/accounts/groups, asset_processor_eula
  update_tool_eula, asset_processor resubmit notices and launch_settings,
  names_and_roles group_index, tool_consumer_profile for a course,
  developer_keys#index at /accounts/:id/developer_keys/:key_id,
  support_helpers asset_processor/turnitin, mock_lti subscription_handler
  (Rails raises MissingTemplate there; needs probing).
- The rest of the area's `Fallback(` sites (work order step 3).
- The three new HTML launch handlers repeat the same 1.1 guard list; a
  shared preflight would cut about 15 `Fallback(` lines.
