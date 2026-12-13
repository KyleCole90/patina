# Wave 24: lti-quizzes-pages

Area: `routes/lti*`, `routes/dev_keys*`, `routes/quizzes*`, `routes/respondus*`,
`routes/pages*`, `routes/k5_subject.rs`. Slot 4.

## Counts

| | cp23 | now |
|---|---|---|
| `Fallback(` sites in the area | 36 | 23 |
| cp23 proxied requests, in the check suite | 0 | 0 |
| cp23 proxied requests, outside the check suite | 0 | 0 |

cp23 already proxied nothing, so the proxied counts cannot go down. Gate 2's
Rust-mode runs had the same failures as external mode, or fewer.

## Landed

- `073cc7c44d6` lock: add onig and web's flate2 (Cargo.lock only).
- `499ceeca509` lti, quizzes: serve the area's Rails fallbacks.
  - Quiz blank names: Onigmo regexps through `onig`. A bad regexp raises the
    quiz show 500 page with its js_env, tab and Student View button, and no
    cache_buster. The ErrorReport records the `take` route default.
    Taking a quiz touches the submission.
  - Quiz destroy in a paced course; the API destroy serializes all_dates
    with the overrides it loads.
  - Tool finder: Rails' full ORDER BY for matching tools, so ties resolve as
    in Rails (from_url, find_matching_in, install upgrades, AGS line items).
  - AGS line item create runs `migrate_to_1_3_if_needed!` for an assignment
    whose links and line items are gone.
  - Developer key URLs normalized as `validates_as_url` does; public JWK
    update with oidc_initiation_url; IMS tool proxy re-registration in
    course contexts; ruby_uri's unported branch.
  - Logout service callbacks in Rails' Redis cache format (0x00 and
    zlib-compressed 0x01 entries, through `flate2`).
  - LTI apps: full ICU collation.
- `402b1c0c362` lti: migrate 1.1 assignments and module items.
  - A client-id install over a 1.1 tool migrates in-process (test and
    development, as Rails' `delay_if_production` does). Assignments get
    their primary link, coupled line item and results; 1.1 module items get
    a new resource link and point at the new tool. Invalid URLs and
    blueprint locks skip the item, as Rails' rescue does.

New crates: `onig` (Onigmo regexps, as Ruby), `flate2` (zlib for Rails
cache entries).

Gate harness: `rust/scripts/w24-lqp/` (run.sh CASESET; sets take, paced,
ties, jwk, rereg, names, upgrade, all).

## Left

Owned by other areas:

- grading: `grade_passback.rs:611` (Submission.create!),
  `grade_passback.rs:705` and `quizzes/submit.rs:1158`
  (submit_homework_precheck's asset processor notification,
  submissions_grading.rs).
- auth: `grade_passback.rs:316`, `respondus.rs:610/616/618`.
- assignments: `quizzes/common.rs:2843`, `ags_writes/assignment.rs:95`
  (needs assignments' `update_submittable`, now `pub(super)`).
- discussions: `k5_subject.rs:1095`.
- calendar: `pages/api_handlers.rs:1562`.
- groups: `pages/api_handlers.rs:2377` (canvas_a11y).
- shared: `ags_scores.rs:102` (time_parse).

Mine, not done:

- `service_gates.rs:62`: LTI 2 message launches. Needs the variable expander
  and tool proxy capabilities; large.
- `tools_ctx.rs:60`, `:156`: group and account external tool launches.
- `grade_passback.rs:449`: Quizzes.Next versioned submission commit/revert.
- `grade_passback/pox.rs` x4: libxml2 recovery parsing of malformed POX
  bodies. No crate reproduces libxml2's recovery.
- `data_services.rs:86`: the live-events subscription service forward.
  Gating needs a fake service and a Rails config change.
- `notice_handlers.rs:259`: SQS delivery.
