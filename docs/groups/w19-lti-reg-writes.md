# Wave 19: lti-reg-writes

Worker for the LTI registration writes on the "Left" list of
`w18-lti-gates.md`. Slot 2. Gate scripts: `rust/scripts/lti-reg-writes/`
(`run.sh SET[,SET]`; sets `dup`, `ctl`, `ctlc`, `dep`, `ov`, `hist`).

## What changed

| Commit | What |
|---|---|
| a7784a7f11a | `db::lti_reg_rows`: domain duplicate lookups, Rails' context control upsert and tracked-control SQL, history inserts |
| 16407cb25e8 | `check_domain_duplicates`, controls create and controls/bulk |
| cb8720a70ca | deployment destroy, registration reset, overlay_history, `include[]=overlay_versions` in the registration JSON |
| efb25737832 | registration history (first page) |

Notes on behavior that had to match Rails exactly:

- Controls create compares raw params to integer ids, as
  `build_anchor_controls` does. A string `account_id` (form post or JSON
  string) for a sub-account directly under the deployment's account builds
  an anchor equal to the control. Its `save!` then fails uniqueness, the
  transaction rolls back, and Rails renders 422 `{"errors":[]}`. A string
  `deployment_id` never anchors. Bulk create `to_i`s every id, so it has
  neither quirk.
- Deployment destroy is `ContextExternalTool#destroy`. Every control of
  the tool is set to `deleted` with no `updated_at`. The placement sync
  runs. The identity hash and `updated_at` change only when the state
  changes, and the context is touched after the commit. It falls back
  before writing when `infer_defaults` or validation would change or reject
  the tool.
- Reset writes the `Lti::OverlayVersion` that `create_version` makes:
  Hashdiff without `preserve_key_order`, so the deleted keys are sorted by
  name. The overlay update sets only the changed columns. The response is
  rendered once with the reset overlay before any write.
- `api_json(only: JSON_ATTRS)` orders keys as `JSON_ATTRS`, not by column.
- overlay_history reads versions with no `ORDER BY`, as Rails does.
  History orders `created_at DESC, id DESC`, then by the bookmarker's
  columns ascending. It preloads snapshot controls with no order and groups
  them by deployment in the order they come back.

## Gates

- Gate 1 (HTTP + full public-schema row diff, both servers, unauthorized
  and logged-out cases): dup 10/10, ctl+ctlc 33/33, dep 10/10, ov 18/18,
  hist 9/9.
- Gate 2, both modes:
  - `registrations_controller_spec.rb` fails the same 26 examples in both
    modes;
  - `context_controls_controller_spec.rb` fails the same 5;
  - `deployments_controller_spec.rb` fails the same 1.
  - Rust served 195 of the 203 requests to the dup/controls routes (the 8
    fallbacks: account plus course, root-account controls, sub-account
    gate), all 19 deployment destroys, 31 of 36 overlay_history, reset and
    show-with-versions requests (5 invalid limits), and all 16 history
    requests.
- Gate 4: every mutation was caught. The mutations: domain lowercasing,
  the anchor-equals-control 422, destroy's control update, reset's key
  sort, the overlay_history limit, and history's snapshot merge.
- `write-safety/check.py`: 0 before each commit.

## Counts

- `Fallback(` in `routes/lti` went from 533 at d603baf3b80 to 585 in this
  worker's tree. Each ported action replaces one whole-route gate fallback
  (`g::controls`, `g::registrations_next`, `g::registrations_history`)
  with narrower in-handler guards.
- Proxied cp18 hits, from `proxied-hits.py` over cp18-rust and
  cp18-proxied:

  | Reason | Hits | After this wave |
  |---|---|---|
  | lti registrations next action | 13 | reason gone |
  | lti registrations history | 7 | reason gone |
  | lti registration overlay versions | 2 | reason gone |
  | lti context controls or deployments action | 31 | now only deployments create (10) |
  | lti registrations action | 147 | check_domain_duplicates (15) served |

## What is left and why

- Deployments create (10 hits) runs `Lti::Registration#new_external_tool`.
  It applies the overlay to the internal configuration (only the
  no-overlay case is ported, in `dev_keys/lti_config.rs`), runs
  `to_deployment_configuration` and `ContextExternalToolImporter`, and the
  `ContextExternalTool` callbacks enqueue an `update_unified_tool_id`
  delayed job (priority 20, `max_attempts` 1, `synchronous: true` kwargs).
  Then comes a control plus a `control_edit` history entry. Not started.
- Registration create/update/destroy, install_from_template, bind and
  unbind (about 90 hits) need `CreateRegistrationService`,
  `UpdateRegistrationService` (`track_changes` history) and
  `AccountBindingService`. `DeveloperKeyAccountBinding` updates enqueue
  `manage_external_tools` n_strand jobs, and no Rust helper writes those
  yet. Not started.
- validate (19) fetches a URL or validates a pasted configuration with
  json_schemer's messages. Not started.
- Update requests (show, latest, apply) need
  `Schemas::InternalLtiConfiguration.from_lti_configuration`. Not started.
- The registrations list with inherited or Site Admin registrations (34) is
  cached through `MultiCache`. Not started.
- Fallbacks kept in the ported actions:
  - history pages after a bookmark;
  - overlay_history invalid limits (Rails renders twice: 422 plus an error
    report);
  - controls create with both an account and a course, in Site Admin, for
    a root account, or with a uniqueness conflict;
  - bulk with ids written two ways or inherited registrations;
  - reset in Site Admin.
- Gaps in the shared external-tools destroy, found here and left alone:
  - It sets `updated_at` on the controls and skips already-deleted ones;
    Rails' `update_all` does neither.
  - In production, `clear_tool_domain_cache`'s
    `delay_if_production.invalidate_inherited_caches` enqueues a delayed
    job, which neither destroy writes. The test environment runs it inline
    as cache deletes.

## Harness lessons

- After a spec run on the slot, `setup.rb` must clear the special-account
  caches and turn `DeveloperKey.default`'s Site Admin binding on.
  Otherwise every token is invalid on both servers. `run.sh` resets the
  Rails server's caches (`X-Canvas-Test-Reset`) right after setup.
- Long builds and commit requests outlive the 2-hour background limit.
  Run builds detached (`setsid nohup`) and watch for their exit. A ready
  commit request survives its requester exiting.
