# Wave 25: lti

Area: `routes/lti*`, plus LTI asset processors and LTI content items wherever
they fall back (submissions, discussions, graphql, groups_collab). Slot 14.

## Counts

| | cp24 | now |
|---|---|---|
| `Fallback(` sites in `routes/lti*` | 15 | 14 |
| Asset-processor and content-item sites outside `routes/lti*` | 15 | 4 |
| Area total | 30 | 18 |
| cp24 proxied requests in the area, in the check suite | 0 | 0 |
| cp24 proxied requests in the area, outside the check suite | 0 | 0 |

cp24 already proxied nothing in this area, so the proxied counts cannot go
down. Gate 1 had 0 proxied requests across 104 cases.

## Landed

- `c9a12603b94` lti: serve asset processor notices and data services.
  - Asset processor notices (`lti/asset_processor/resubmit.rs`, `Notifier`).
    These now run in Rust:
    - every `submit_homework`, including the API submit, the AGS score
      submission extension, grade passback and SpeedGrader;
    - REST and GraphQL discussion entry create, update, delete and restore;
    - the four bulk resubmit actions (`misc.rs`).

    Rust saves the `Lti::Asset` rows as Rails does. It checks processors by
    id, and the first tool with an active handler for the notice gets one.
  - Notice signing. In the test stack, Rails has no `Lti::KeyStorage`
    present key and raises `NoMethodError: undefined method 'sign' for nil`.
    Rust does the same, after the same writes:
    - the assets;
    - the lazy `lti_context_id` saves on the course and on the tool's context.

    For a discussion entry, the raise happens inside the entry's save
    transaction, so Rails rolls the save back. Rust runs the same check
    before it writes (`entry_precheck_ctx`), so only the ErrorReport is left.
    The GraphQL reports carry `inst.team` `vice`. `CreateDiscussionEntry`'s
    report also names the topic's context.
  - Data services (`lti/data_services.rs`):
    - LTI Advantage subscription index, show, create, update and destroy;
    - LTI 2 subscriptions through the tool proxy (`service_gates/submissions.rs`).

    Both now talk to the live events subscription service (JWT, StartKey and
    EndKey, the owner and updater fields, context validation). The service
    must be configured; in the test environment it is not, and the request
    answers Rails' 500. A person without `manage_data_services` gets Rails'
    empty 422 and its ErrorReport. A 204 from the service has no body and no
    content type.
  - Discussion topic pages render `ASSET_PROCESSOR_EULA_LAUNCH_URLS`.
  - Error reports for `/api/graphql` take their format from the request's
    `Accept`, since GraphQL is routed outside `ApiRouteSet`. A browser-like
    Accept is `html`, as in Rails.
  - Gate harness `rust/scripts/w25-lti`, with three case sets:
    - `notify`: no notice handler;
    - `notify_h`: active handlers;
    - `ds`: data services against `fake_les.py`, an echo service in its own
      container (`canvas-les-14`). Slot 14 alone mounts a dynamic_settings.yml
      that points the subscription service at it.

## Gates

- Gate 1: `notify` 29/29, `notify_h` 29/29, `ds` 46/46. Each compares HTTP and
  a full DB row diff, including the unauthorized and logged-out cases. All
  104 were served by Rust.
- Gate 2 (check-suite ids, slot 14), external and rust: 680/680 pass in each
  mode, across:
  - `lti_api_spec` 2
  - `subscriptions_validator_spec` 22
  - `selenium/lti/ims/asset_processor_spec` 2
  - `discussion_entry_restore_spec` 6
  - `discussion_topics_api_spec` 245
  - `submissions_api_spec` 403
- Gate 4: the mutation changes the data services JWT's `RootAccountId` and
  skips the entry precheck. Gate 1 then gives `ds` 30/46 and `notify_h` 18/29.
- write-safety: no new flags. The two `add_owner` calls carry
  `// write-safety:` because their only write is the 422's ErrorReport, and
  they answer it themselves.

## Left, and why

- `notice_handlers.rs` `PNS notice JWT and its delivery`: only when a signing
  key exists. This needs the JWK signing and the PNS delivery to the tool.
  No stack here has a key, so no gate can reach it.
- `grade_passback.rs`:
  - 316: token reasons from the shared token decoder;
  - 449: Quizzes.Next `QuizzesNextVersionedSubmission` commit and revert;
  - 611: no points possible without a submission;
  - 708: `GradeError::Fallback` passthrough.

  No check-suite spec or gate input reaches them.
- `grade_passback/pox.rs` ×4: libxml2 recover mode for malformed POX. No spec
  sends malformed XML, so there is no Rails output to match.
- `ags_scores.rs:102`: timestamps outside chrono's range.
- `ags_writes/assignment.rs:95`: linked quiz, discussion, wiki or peer review
  save callbacks.
- `service_gates.rs:62`: LTI message launch and registration.
- `tools_ctx.rs:60/156`: group and account tool launches.

  All of these need launch rendering (variable expander, LTI 2 message), which
  this wave did not reach.
- Outside `routes/lti*`:
  - `assignments/api_crud.rs:1058`: the complex `asset_processors` param;
  - `assignments/pages.rs:2812`: shared with plagiarism and annotation;
  - `groups_collab/collab_writes.rs:181/313`: content-item collaborations.

  No gate input reaches them yet.

## For other owners

- submissions: `copy_attachments_to_submissions_folder`
  (`db/src/submissions_grading.rs`) differs from Rails when the upload is not
  already in the submissions folder. It omits the cloned item, `migration_id`
  and the `processed` state, and the folder's `root_account_id` differs. The
  gate avoids this by seeding the upload in the submissions folder.
