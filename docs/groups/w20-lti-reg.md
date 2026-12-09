# Wave 20: LTI registrations, deployments, controls

Worker for the "Left" list of `w19-lti-reg-writes.md`. Slot 2. Gate
scripts: `rust/scripts/lti-reg-writes/` (`run.sh SET[,SET]`; new sets
`val`, `ur`, `werr`, `lst`, `unb`; env `SA_ON`, `NEXT`, `INHERIT`,
`UNBIND`).

## What changed

| Commit | What |
|---|---|
| 05ba07d2bc4 | `dev_keys/lti_config.rs`: `placements` and `message_settings` shared with the update requests |
| 53c738ae3ce | registrations controller `before_action` chain, configuration validate, update request show, latest and reject, the list with Site Admin and inherited registrations |
| 7e2bdaedf2f | "jobs: DeveloperKey tool management job": `manage_external_tools_on_shard` on the `developer_key_tool_management` n_strand |
| 264e87ccb4f | "lti: one ContextExternalTool#destroy": the external tools API destroy shares the deployment destroy's checks and writes |
| queued | "lti: registration unbind" (gated; still in the commit queue when this doc was written) |

Notes on behavior that had to match Rails exactly:

- `schema.rs` validates against `schemas.json`, which
  `dump_schemas.rb` dumps from Rails. It reproduces json_schemer 2.5's
  classic output: keywords in the meta-schema's order, a Symbol `type`
  skipped, `oneOf` with more than one match, `if`/`then` through adjacent
  results. `schema_corpus.rb` dumps 70 cases from Rails, and a unit test
  checks every message.
- `MultiCache` is the null store in the test environment, so the list
  reads Site Admin bindings and overlays from the database. In production
  Rust writes don't clear Rails' `MultiCache` entries.
- Unbind destroys the account's local copy of the template:
  - its tool configuration;
  - each deployment, through `ContextExternalTool#destroy`;
  - then the copy itself.
  It falls back before writing when the copy is missing (Rails raises
  `LocalAppNotFound`, or captures it with the templates flag off), or when
  the copy has an IMS registration or bindings.
- The developer key binding's `update_tools!` queues
  `manage_external_tools_on_shard(:disable_tools_on_active_shard!,
  account, start_time)` on the `developer_key_tool_management` n_strand.
  It runs only when the key has a tool configuration.
- The external tools API destroy now uses the deployment destroy's code.
  This closes the w19 gaps: controls are set `deleted` with no
  `updated_at`, already-deleted controls included, and the placements
  sync. It also falls back before writing where `infer_defaults` or
  validation would change the tool.

## Gates

- Gate 1:
  - `val`, `ur`, `werr`, `dup`: 81/81.
  - `lst` with `SA_ON=1 INHERIT=1`: 12/12. Plain `lst`: 12/12.
  - `unb` with `UNBIND=1 NEXT=1`: 11/11.
  - `dep`, `ov`, `hist`, `ctl`, `ctlc` with `NEXT=1`: 70/70.
  - The DB diff covers `delayed_jobs`. gate1.py masks the handler's
    epoch `start_time`.
- Gate 2, both modes, with identical failure sets on each side:
  - lti registrations controller spec: 26 failures each.
  - lti deployments controller spec: 1 failure each.
  - lti context controls controller spec: 5 failures each.
  - `external_tools_api_spec`: 9 failures each.
  - `external_tools_controller_spec`: 259 failures each, broken on Rails
    here.
  - On those five specs Rust served 645 requests and proxied 119.
- Gate 4:
  - Batch 1: three of four mutants caught. The Site Admin "Instructure"
    mutant survived because the fixture's Site Admin registrations were
    written by a Site Admin user, who renders as "Instructure" anyway.
    `setup.rb` now sets a plain user as `updated_by` on one of them.
  - Batch 2: four of four caught:
    - the Site Admin check, by the list and show cases;
    - the job's method, by the `delayed_jobs.handler` diff;
    - skipping the local copy's deployment destroy, by the
      `context_external_tools` and `lti_context_controls` rows;
    - skipping the control deletes, by the external tools and deployment
      destroy cases.

## Counts

- `Fallback(` in `routes/lti` (and `lti.rs`) went from 579 at b6cc6d6f42a
  to 609. Whole-route fallbacks became narrower per-action guards, the
  same way as in w19.
- Proxied reasons. "Before" is from `w19-lti-reg-writes.md` (all of
  these sat under the blanket `lti registrations action` reason, 132
  out-of-suite hits at cp19). "After" is from this wave's gate 2 runs of
  the registrations, deployments and context controls specs.

  | Reason | Before | After |
  |---|---|---|
  | validate | 19 | served |
  | update requests show, latest, reject | in the blanket reason | served |
  | inherited and Site Admin list | 34 | served, except sort ties |
  | create, update, destroy, bind, unbind, install | about 90 | unbind served; update 33, create 25, install 11, bind 9 |
  | accepted update request apply | in the blanket reason | 2 |
  | deployments create | 10 | 10 |

## What is left and why

- Create, update, bind, install_from_template, accepted apply and
  deployments create (about 90 hits) all write through
  `CreateRegistrationService`, `UpdateRegistrationService` or
  `InstallTemplateRegistrationService`. Each one saves:
  - a `DeveloperKey` (normalizers, scope validation, `after_create`
    bindings);
  - an `Lti::ToolConfiguration` (`ToolConfigurationCleaner`, schema
    validation, the `update_unified_tool_id` job);
  - an `Lti::Overlay`;
  - and, through `new_external_tool`, a `ContextExternalTool`
    (`ContextExternalToolImporter`).
  Update also writes `track_changes` history entries. None of these model
  saves has a Rust port yet. They are one shared piece of work, and should
  be ported once as model-save helpers before any of these actions.
- Registration destroy runs `DeveloperKey#destroy` (about 12 callbacks,
  the `destroy_external_tools!` job). Unbind's code covers the rest.
- Dynamic registration `create`, `update` and `show_configuration`
  (unregistered, 0 check-suite hits) need
  `Lti::TokenValidationService`, which Rust doesn't have yet.
- Fallbacks kept on purpose:
  - list sort ties (Ruby's unstable `sort_by`);
  - overlay_history with an invalid limit (Rails renders twice);
  - bind in Site Admin or without on or off (Rails renders twice);
  - unbind without a local copy, or of a copy with an IMS registration or
    bindings.
- In production, `clear_tool_domain_cache` enqueues
  `invalidate_inherited_caches`, which no Rust destroy writes. The test
  environment runs it inline as cache deletes.
