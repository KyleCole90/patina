# w29 graphql-docs (Opus, slot 1)

This report continues the paused wave 27 worker (notes in
`/scratch/wave27/graphql-docs/`, handoff `HANDOFF.md`).

## Counts

| | before | after |
|---|---|---|
| `Fallback(` code sites in `rust/crates/web*` | 3 (`graphql.rs:559`, `:593`, `:604` at cp28) | **0** |
| Callers of `proxy::forward`/`forward_parts`/`send` | 0 (dead code) | code deleted |
| `Proxied` marker checks | 31 (never set) | 0 |
| `CANVAS_UPSTREAM` required by `canvas-server` | yes | no |

A new test, `rust/crates/web-core/tests/no_fallback_exits.rs`, fails on any
free-text `Fallback(` in a web crate. The `Fallback` struct stays, because
its named exits (`NOT_FOUND`, `RAISED`, `AFTER_WRITE` and others) are the
controller-rescue exits that about 97 call sites read. Only free-text
construction went away. The free-text form never reached Rails: the
rescue dispatcher (`page::finish`) answered it with the bare failsafe 500.

## Landed

| SHA | What | Gates |
|---|---|---|
| `0d2eaf3a27c` | Bind GraphQL document resolvers before execution (registry) | G1 475/475, G4 (wave 27), G2 registry suite: all 99 batches 0 failures (last 7 this session, logs `g2-*-reg-*-4[6-9]`, `-50`) |
| `2be421dc660` | Preserve nested GraphQL field error paths (projection) | G1 76/76 (wave 27), and again on the w29 server: 76/76 identical, 76 served by Rust |
| `378a25f0c6d` | Name the last GraphQL exits instead of Fallback | G1 `unported` probe: Rust 500 + ErrorReport (intended), projection 76/76 |
| `5d1b237a9a6` | Delete the dead Rails proxy plumbing | cargo check of the 11 touched crates, `no_fallback_exits` passes, write-safety: 0 fallbacks after a write, G2 Rust 195 examples / 0 failures (`assignments_spec` 118, `groups_pages_student_spec` 60, `grades_spec` 12, `groups_navigation_spec` 4, `graphiql_spec` 1) |

No Gate 4 for the last two commits. One deletes code that never ran (no
caller sets `Proxied`), and the other only renames the exit (it was a
500 already), so there is no behavior for a mutant to change.

## What the GraphQL exits do now

* **Document outside the ported fields** (`run_projection`): raises
  `NotImplementedError` ("GraphQL document outside the ported fields: ...")
  before any resolver runs. Rust answers Rails' API 500 and writes an
  `ErrorReport`. Rails would have answered the query. **This is the
  remaining GraphQL gap, not parity.** The registry serves 1,283 of 2,528
  schema fields (`w27-graphql-docs-inventory.md`). An ad-hoc document that
  selects anything else gets this 500. The check suite sends no such
  document (cp28: 0 proxied).
* **Projection reshape miss**: `Fallback::after_write` for queries and
  mutations alike. It can only fire on a Rust bug, after the resolver ran.

## Not landed: the 4 remaining mutations, validator, generic resolver

The paused worker left these unwired and ungated. They are saved as
`/scratch/wave27/graphql-docs/w29-unlanded-mutations.patch` (7,057 lines,
applies at `2be421dc660`). It contains:

* `createAssignment`/`updateAssignment`/`createSubmission`/`saveRubricAssessment`
  roots (`exec/roots/writes/`), plus shared extractions in `web-core`
  (`rubric_assessments_save.rs`, `copy_attachments_to_submissions_folder`,
  `CreateCaller::Graphql`). The extraction rewrites the REST rubric-save path
  (−1,448 lines in `web-submissions`).
* `exec/validate.rs` (graphql-ruby validation and anti-abuse limits) and
  `exec/resolve.rs` (a generic schema-driven executor).
* Probe scripts `create_assignment`, `create_submission`,
  `save_rubric_assessment`, `multi_root`, `schema_wide`.

I didn't land them, for these reasons:
1. The payloads hold only a handful of fields. The one real UI caller,
   `createSubmission` in `ui/shared/assignments/graphql/student/Mutations.js`,
   selects the full `StudentAssignmentSubmission` fragment, so it would
   still get the 500. The UI saves rubric assessments over REST.
2. `resolve.rs` returns `null` for any field it doesn't know. That is
   silently wrong data, which is worse than the explicit 500.
3. Gating the REST rubric-save rewrite needs a full G1, DDB, G2 and G4
   cycle that this session's usage budget did not cover.

A follow-up should serve the UI's `CreateSubmission` document by running the
read-side `StudentAssignmentSubmission` projection after the write.

## Spec patches (unpatched, 3 rounds each mode, w29 server `w29-server`)

| Patch | Rails | Rust | Verdict |
|---|---|---|---|
| `block-editor-spec.patch` | (landed by coordinator, `c1d6dccf719`) | | KEEP (both failed, wave 27) |
| `gradebook-render.patch` | (landed by coordinator, `c1d6dccf719`) | | KEEP (both failed, wave 27) |
| `assignments-spec.patch` (`assignments_spec.rb:1232`) | 3/3 pass | 3/3 pass (and 118/118 in the full file) | **DROP**: the wave 27 Rust failure did not reproduce, and neither mode fails |
| `gradebook-message-spec.patch` (`gradebook_message_students_who_spec.rb:221,236`) | 6/6 pass | 1 failure in 6 (`:221` round 1, `ElementNotInteractableError` on `#body`) | **DROP**: Rust-only flake. Under the timing-mask rule the patch can't land. The dialog's `#body` is not yet interactable under Rust's faster responses. Rust-side follow-up |
| `group-files-spec.patch` (`groups_pages_student_spec.rb:411`) | 3/3 pass | 3/3 pass (and 60/60 in the full file) | **DROP**: no failure in either mode |

Logs: `/scratch/wave27/graphql-docs/g2-{external,rust}-verdict-{1,2,3}.log`.

## Notes for the coordinator

* The shared commit guard target (`/scratch/cargo/guard`) had a stale
  `canvas-core`. The registry commit was refused twice with
  `no method named to_param found for GlobalId` in `serializers`, which builds
  on rust-port. I ran `cargo clean -p canvas-core` in that target under
  `guard-seq.lock`, and the next try landed.
* `rust/crates/web/tests/ctx.rs:81` (`cookie_key: Some(..)` vs `CookieKey`)
  fails to compile on rust-port. I didn't cause it and didn't fix it.
* `web-core/Cargo.toml` still lists `hyper-util`, now unused there. I left it
  so `Cargo.lock` doesn't change alongside code.
* `rust/scripts/both-modes.sh`, `parallel-specs.sh` and `rust-test-server.sh` still
  pass `CANVAS_UPSTREAM`, which the server now ignores.
