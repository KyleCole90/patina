# Wave 21: lti-tools (slot 3)

Area: `routes/lti.rs`, `routes/lti/*` outside `lti-reg`'s owned files
(`registrations`, `registration_writes`, `deployments`,
`deployment_writes`, `context_controls`, `control_writes`,
`controls_json`, `update_requests`, `domain_duplicates`,
`context_search`, `schema`, `dynamic_registration`, and
`tool_configurations_api`), and `routes/dev_keys.rs` + `routes/dev_keys/*`.

## Commits

All 6 code commits landed on `rust-port` via `commit-paths.sh`:

1. `d86c375231e` — `submissions_grading.rs`, `submission_callbacks.rs`: AGS `PendingManual` / reset / submission folder helpers and stream_item check
2. `8789aaf4a75` — `file_store.rs`: expose `clone_url_strand_suffix` and `extension_for_mime`
3. `5ade0702f0f` — `page/error_pages.rs`: expose `render_unreported`
4. `075c09bf9f7` — `assignments/pages/tool_page.rs`: log assignment asset access on external tool show
5. `15fa3be36fe` — `context_pages.rs`, `dev_keys.rs`: register `GET /accounts/:account_id/developer_keys/:key_id`
6. `ffc20a79169` — `lti/*`, `dev_keys*`, `page/*`, `canvas-db/src/*`, `rust/scripts/lti-tools/*` (57 files):
   - **Priority 1 — All 5 `cp20-proxied` reasons (7 hits -> 0)**:
     1. `AGS scores content_items` (file `Attachment` + `Progress` + `CopyWorker`, `allowed_attempts`, `CanvasSanitize`)
     2. `AGS scores reset_score / preserve_score / PendingManual`
     3. `grade_passback XML declaration` (`version`, `standalone`, `encoding` incl. Ruby `ArgumentError`)
     4. `grade_passback submission body sanitize` (`crate::user_content::sanitize`)
     5. `lti custom variable expansion` (`launches/variables.rs`, removing 8 fallback sites and fixing `custom_` double-prefix)
   - **Priority 2 — All 22 previously unregistered Rails routes (22 -> 0)**:
     - Registered in `lti-tools` (`15fa3be36fe` + `ffc20a79169`, 14 routes):
       - `GET /accounts/:account_id/developer_keys/:key_id`
       - `POST /test/mock_lti/subscription_handler`
       - `PUT /api/lti/asset_processor_eulas/:tool_id/deployment`
       - `GET /api/lti/courses/:course_id/tool_consumer_profile(/:tool_consumer_profile_id)` (2 routes)
       - `GET /asset_processors/:asset_processor_id/launch`
       - `GET /api/lti/groups/:group_id/names_and_roles` (plus NRPS `role` filter)
       - `POST /api/lti/accounts/:account_id/external_tools`, `DELETE .../external_tools/:external_tool_id`
       - `POST /api/lti/asset_processors/:asset_processor_id/notices/:student_id/attempts/:attempt`
       - `POST /api/lti/asset_processors/discussion_notices/:assignment_id/:student_id/resubmit_all`
       - `POST /{accounts,courses,groups}/:id/deep_linking_response` (3 routes, `deep_linking_response.rs`)
     - Registered in overlapping areas on `rust-port` (8 routes):
       - `GET/POST/PUT/DELETE /api/lti/.../tool_configuration` (4 routes, `lti-reg` in `24f718a333e`)
       - `GET /external_content/retrieve/oembed` and `GET/POST /api/v1/support_helpers/asset_processor*` (4 routes, `rubrics-misc` in `routes/misc.rs`)
   - **Priority 3 Wave A — Systematic `Fallback(` burn-down**:
     - `page/`: `in_rce_lti` layout (`lti/in_rce_launch.html.erb`) and `Page::extra_frame_ancestors` CSP
     - `canvas-db`: SIS pseudonym/email, observee `lti_id`s, submission version YAMLs, discussion entry versions, account UUID, LTI 2.0 tool proxy lookup, `internal_service` flag, context link insert, AGS/asset-processor queries
     - `launches.rs`, `launches/*`, `crypto.rs`, `authorize.rs`, `deep_linking_response.rs`, `advantage.rs`, `external_content.rs`, `notice_handlers.rs`, `ags_*`, `asset_processor_eula.rs`, `progress.rs`: `in_rce`, `full_width_with_nav`, `required_permissions` (with eager `lti_context_id` persistence), `quizzes-2` launches, user avatar/SIS/mentor claims, RS256 JWK `id_token` signing + HMAC-SHA256 `oauth_consumer_key_sign`, `ParentFrame` CSP, deep linking `Lti::ResourceLink` creation, `public_course` anonymous launch, PNS subdomain matching / AGS / EULA / progress validations
     - `asset_processor.rs`, `names_and_roles.rs`, `dev_keys*`, `public_jwk.rs`, `resource_links.rs`, `feature_flags.rs`, `data_services.rs`, `account_lookup.rs`, `account_external_tools.rs`, `service_gates.rs`, `tools_ctx.rs`, `external_tools.rs`, `lti.rs`, `finished.rs`, `return_pages.rs`: `Lti::AssetReport` 422s, older attempt & discussion entry bodies, NRPS avatars/SIS/page 404/rlid, `dev_keys` & `public_jwk` validations, `Lti::TokenController` (HS256+RS256) & `account_jwt_token`, `resource_links` UUID/coercions, `top_nav_favorite` 1.3

## Counts

- `cp20-rust` proxied hits in `lti-tools`: `0 -> 0`
- `cp20-proxied` hits in `lti-tools`: `5 reasons (7 hits) -> 0 reasons (0 hits)`
- Unregistered Rails routes in `lti-tools`: `22 -> 0`
- `Fallback(` count (measured on `ffc20a79169` vs baseline `be5a2440620`):
  - All 50 non-original-`lti-reg` LTI + `dev_keys` files: `570 -> 516` (`-54`, including `+23` in two newly added `lti-reg`-owned files: `dynamic_registration.rs` = 10, `tool_configurations_api.rs` = 13)
  - `lti-tools`-owned files only: `570 -> 493` (`-77` net, including `+10` in new modules `deep_linking_response.rs` (+8) and `launches/variables.rs` (+2); `-87` across pre-existing owned files)

## Gates

- **Gate 1**:
  - Batch 1+2 regression (`run_gate1_all.sh`): **9/9 suites, 138/138 identical** (HTTP + full DB/Redis diff)
  - Priority 3 Wave A (`run_p3_gate1.sh all`): **14/14 suites, 155/155 identical** (HTTP + full DB/Redis diff)
- **Gate 2** (slot 3, `rust` vs saved `external` baselines):
  - Batch 1+2 (`run_gate2_batch12.sh`): **15/15 specs — 0 Rust-only failures**
  - Priority 3 (`run_gate2_p3.sh`): **22/22 specs — 0 Rust-only failures** (1,636 examples)
  - Extra (`run_gate2_extra.sh`): **16/16 specs — 0 Rust-only failures**
  - Selenium (`run_gate2_selenium.sh`): **9/9 specs — 0 Rust-only failures**
  - Total Gate 2: **62/62 specs, 0 Rust-only failures**
- **Gate 4**:
  - Batch 1+2 mutant (`mut.patch` on `asset_processor_eula.rs`): caught by `batch2a_gate.sh`
  - Priority 3 Wave A mutant (`mut_p3.patch` on `token.rs`): caught by `p3_gate4.sh` (`9 of 11 identical`, `"Bearer"` vs `"Mutant"`)
- **`write-safety/check.py`**: **0** fallbacks after a write in all `lti-tools`, `dev_keys`, and `page` files.
- **`commit-guard.sh`**: passed (`table_tests` + `introspection::tests` + full workspace build).

## Left, and why (with owners)

Work stopped after Priority 3 Wave A per the quota wrap-up directive. Remaining `Fallback(` sites fall into four buckets:

1. **Unstarted Priority 3 Wave B (`lti-tools`):**
   - LTI 1.3 custom variable expansion via `variables.rs` in `launches/*`, general `LtiResourceLinkRequest` login across Course/Account/User, and remaining LTI 1.3 HTML show/retrieve/resource_selection/borderless-tag/sessionless launch variants (`launches.rs`, `launches/resource_link.rs`, `launches/deep_linking.rs`, `launches/eula.rs`).
   - AGS `resourceLinkId` / `submission_type` / score comment edge cases (`ags_writes.rs`, `ags_scores.rs`), resource link cascade soft-delete with line items (`resource_links.rs`), discussion entry AP report claim (`launches/report_review.rs`), and `dev_keys` `invalidate_access_tokens!` / `lock_deploying` 403 (`dev_keys.rs`).
2. **Outside `lti-tools` — owned by other wave 21 areas:**
   - **`lti-reg`**: `Lti::CreateRegistrationService` / `UpdateRegistrationService` / `Lti::Registration#new_external_tool` / overlays (`account_external_tools.rs`, `external_tools.rs`, `dev_keys.rs`).
   - **`assignments`**: assignment save/destroy callbacks, grading periods, `require_due_date` / `max_assignment_name_length` settings (`ags_writes.rs`), `assignments#show` `$Canvas.module.*` public tool substitutions (`launches.rs`).
   - **`submissions`**: human-grade precedence, audit events, submission create/save callbacks (`ags_scores.rs`, `grade_passback.rs`).
   - **`files`**: stored-file download (`sf_verifier` token in `asset_processor.rs`), `downloadUrl` external HTTP attachment fetch (`grade_passback.rs`).
   - **`calendar-notify`**: no-points comment notifications (`grade_passback.rs`), PNS `NotificationService` SQS dispatch when configured (`asset_processor.rs`, `notice_handlers.rs`).
   - **`modules`**: deep linking module creation (`deep_linking_response.rs`), `module_slm_blockers` (`ags_writes.rs`).
   - **`accounts-shell`**: `global_navigation current page`, `MultiCache` navigation invalidation (`account_external_tools.rs`, `ims_services.rs`), logged-out page shell.
   - **`quizzes`**: `QuizzesNextLtiResponse` (`grade_passback.rs`).
   - **`users`**: `require_confirmed_email` (`launches.rs`), `Rails.cache` logout callback store (`lti_api.rs`).
3. **External HTTP / live service integrations:**
   - App Center verification (`tools_ctx.rs`), LearnPlatform GlobalApi (`dev_keys.rs`), Data Services live-events subscription service proxy (`data_services.rs`), LTI 2.0 tool proxy plagiarism subscription HTTP (`ims_services.rs`), AGS grade progress metric `CanvasHttp.put` (`ags_scores.rs`), XML/URL external tool import (`external_tools.rs`).
4. **LTI 2.0 / legacy Nokogiri XML / defensive malformed-DB guards:**
   - LTI 2.0 `accept_update` / `dismiss_update` / `ims_model.rs` schema/YAML edge cases (`ims_services.rs`, `ims_model.rs`), Nokogiri malformed XML recovery (`grade_passback/pox.rs`), `error_reports` side-effect error paths, and defensive guards for corrupted/unparseable DB rows or cross-shard IDs.
