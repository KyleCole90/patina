# w17 lti-routes (slot 9)

Rails routes Rust never registered (`route-coverage.tsv`: 162 targets in
lti/*, external_content, external_tools outside `/api/v1`, and files in
assessment-question and quiz-submission contexts) are now Rust routes.
Each one ports its controller's `before_action` chain, plus the actions
whose answers need no Rails view. A request that passes every gate goes
to Rails with a named fallback reason. 162 -> 24 targets unregistered.

## Commits
- cb7cd1dea78 api: `Params::tree_json` (shared)
- 174d0346123 files: assessment-question and quiz-submission routes (also
  `gp::render_unauthorized_no_context_in_tab`, so the no-context 401 page
  takes the controller's tab)
- ed6937de3b4 lti: the gates, external_content#success/cancel, and
  `ActivitySlot::clear` (shared)
- this doc and `route-coverage.tsv`

## What Rust serves now
- files (`files/ctx_files.rs`): 404s (a missing question; a quiz
  submission is never `@context`), the login redirect, index's JSON 400,
  quota's 403, JSON destroy, and show/download/preview as bare
  `/files/:id` does, with a no-context 401 page. Also covers
  `/assignments/:aid/files/:id/download` and
  `/quiz_statistics/:id/files/:fid/download`. Falls back: question
  pages for a user (401 page, 500s), `download.:type`, HTML destroy,
  inline_view.
- `external_content#success` (all contexts) and `#cancel`: the oembed,
  dialog and redirect pages, and the `/:id` 401 page and login. Only the
  dialog branch records enrollment activity (the others skip
  `get_context`). The no-context success routes are GET-only, as in
  Rails.
- lti gates (`gates.rs`, `service_gates.rs`, `tools_ctx.rs`, listed in
  `unregistered.rs`): registrations, context controls, deployments, tii
  migrations, resource links, dynamic registration (account routes),
  token, message pages, membership service, LTI 2
  subscriptions/submissions, course authorize/tool_proxy, external_tools
  in groups and accounts, `jwt_token`, `create_tool_with_verification`.
  `/api/` routes answer JSON whatever the `Accept` header (`ApiRouteSet`).

## Gates
- Gate 1 (`rust/scripts/lti-routes/run.sh SET`, HTTP + full DB row diff
  with admin, teacher, student, outsider and logged-out users).
  Remaining non-identical cases are Rails' own noise or proxied requests:
  - files 733/756: the 23 left are error_reports rows on 500s that went
    to Rails on both sides (the proxy's X-Forwarded-For).
  - lti 588/626, and 36/36 on the LTI 2 rerun after the attachment fix:
    the rest are Rails differing from itself (uuids, jwks), proxied
    error_reports, and a random tii migration id.
  - ext_content 427/431: only error_reports rows.
  - tools 110/131: the rest are proxied on both sides (Rails launches).
- Gate 2 (`both-modes.sh --only "external rust"`, check-suite ids):
  external_tools_api, tabs_api, files_controller_api, lti/ims
  authorization, tool_proxy, tool_consumer_profile, lti_app_api: 272
  examples, 0 failures in both modes. None of the new routes had
  check-suite traffic.
- Gate 4: with the AQ index JSON 400 changed to 200 in a scratch tree,
  gate 1 fails both JSON cases (`status 400 vs 200`).
- `table_tests` pass. `Fallback(` in crates/web: 8662 -> 8709. All 47
  new ones are gates in new files, over routes that were proxied whole.

## Left, and why
- `tool_configurations_api` (5), `deep_linking` (4),
  `asset_processor`/launch/eula (4), `account_external_tools`
  create/destroy (2): each needs its own gate study. They had no traffic.
- dynamic registration create/update/show_configuration (JWT only), and
  `external_content/retrieve/oembed` (token check).
- `names_and_roles` for groups and `tool_consumer_profile` for courses:
  their handlers are lti-b's (`ims_services.rs`, `names_and_roles.rs`).
- `test/mock_lti` (3): test-only tool pages.
- Slowed by: all 6 build slots held for hours, /tmp out of inodes for
  about an hour, and 3 cp-over-running-binary misses (remove the
  container before copying).
