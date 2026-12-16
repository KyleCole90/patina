# Wave 26 other

Slot 15, detached from 4a8bbeffaa5. Evidence and scripts in
`/scratch/wave26/other`. The initial path list in `before` has 40 literal
`Fallback(` matches, including a comment, a GradeError variant declaration
and the Vault site handled by auth (0dd816e3cab).

## Landed

- d092528d3fe adds HTTP and database cases, including the Turnitin fake.
- e150a8ebf29 exposes the shared assignment participant lookup.
- b45f576f1a8 handles linked quiz and rubric destruction (3 to 0).
  DestroyPlan excludes the quiz being destroyed and folds the points
  onto the surviving assignment. Corrected topic old_assignment_id.
- af0e30dca60 renders Checkpoints Created with the parent URL and
  reply-to-topic asset. Caller db9be8639cd landed with assignments-pages.
- c1a5dbcaac1 handles Turnitin repair and attachment requests, plus
  VeriCite display (3 to 0). The pinned vericite_api 1.5.3 raises on
  URI.encode under uri 1.1.1 before sending a request. Matched the
  rescued path, including the cached score and refresh timestamp.
- 234f1e78017 handles stored malformed JWK and cache-control exceptions
  (2 to 0), including anonymous exception dispatch and page route data.
- 577abc8df4e adds policy, wiki and accessibility fixtures.

## Verification

- After merging concurrent changes the clean binary matched 42/42
  cases with no proxy. These include 12 quiz deletes with web and API
  refusals, 9 Turnitin repairs and 5 attachment requests against w25o-fakes,
  4 VeriCite requests and 12 JWKS cases with valid and malformed keys.
  Skipping points folding in gate 4 changed assignment and version rows.
- Quiz check-suite files passed 109 examples in each mode. Submission
  show covered 28 files and 847 examples. Rails had a JavaScript failure
  on the proxy submitter example. Rust exposed stale comment alerts.
  Coordinator commits edd8f070e18 and 84f62a4dce6 wait for the expected
  alert and for dismissal. The affected four examples passed in both
  modes after each change. No JWKS or support helper hits in cp25.
- Assignments-pages exercised checkpoint delivery on their slot.
  Notification rows matched including daily summaries. Their initial
  submission ID ordering difference was separate from rendering.
  Final caller gate passed 4/4 and their suite covered 152 examples.
- e14940db34b resolves course and account policies, daily limits,
  channel roots, bounces, grade channels and nickname senders. It
  removes the grading passthroughs and fixes linked content saves,
  syllabus settings/versioning and the scan failure report for long paths.
  Pages and notifications use the same HTML text renderer. The page
  handler and scan signatures depend on the same changes.
- Clean gate 1 passed 22/22 grade cases, 15/15 accessibility cases,
  6/6 wiki notices, all native. The control mutations created a spurious
  job and message for a disabled course, and returned a 500 instead of
  a saved failed scan. Gate 2 passed 131 accessibility and 382 wiki
  examples per mode. Grading covered 1,338 examples in 46 files. All
  passed in Rails, six Rust-mode Grade Detail Tray failures on missing
  SlickGrid cells. An extra cell wait still failed three different cases
  (seen since wave 6). All nine passed unchanged in both modes on retry.
  No grade-detail test edit retained. The suite used the binary before
  the last three gate-1 fixes to sender, syllabus and graded-topic data.
  Merged upstream Turnitin webhook serialization and parallel changes
  to assignment, GraphQL and auth callers before the gate-4 build.
- 3591b6d7538 authenticates Respondus with the login LDAP provider bind
  and persists inferred providers. Seven native cases matched against a
  private OpenLDAP container, including local-password and missing-user
  controls. Gate 4 caught both explicit and inferred provider failures.
  No Respondus requests were present in cp25-rust.
- 542651d8854 from assignments-api removed the shared assignment copy
  preflight in module duplication.
- c508e2bf0b7 preserves form and JSON request data in exception reports
  without consuming the body's stream on normal page requests. All three
  course report cases matched including filtered passwords. The control
  dropped request parameters on both formats. No cp25 traffic at the site.
- 5b9fbd2fd02 and f11f07d93b8 add ttf-parser and subsetter to embed the
  fallback fonts in comment PDFs, and fix the no-context 401 and PDF
  redirect. Five sample documents (ASCII, Latin, Japanese, mixed scripts
  and emoji) and both refusals matched. The PDF comparison uses Poppler
  pdftotext -layout rather than comparing font streams or PDF object IDs.
  The negative control lost the Japanese text. No cp25 requests on the
  index route. Exact WinAnsi widths, rare missing glyphs, text shaping
  and byte-identical Prawn subset streams are not covered by these tests.
- dee5104d94a shares SIS publication with the module callback. Scoped
  recomputation and publication to the completing student. The two-way
  planner checkbox sync now shares the unique doneable tag check. Nine
  native cases matched including no grade, graded, missing endpoint,
  outsider and logged out. The control lost publication, score and
  enrollment rows. 416 examples in 14 files passed in each mode. The
  second Rust run used the planner fix before switching the exceptional
  return to the post-write handler. Rechecked all nine HTTP and DB cases
  after that change.
- 0d49b97100e merges Outcomes Service results into rubric data with
  muted-result filtering, scoped mastery and paging. All 95 cases passed
  across live fake, no provision, 500, multiple pages and external tool.
  The mutation inverted mastery and failed the results comparison.
  Both modes passed 229 examples before the final nil-alignment equality
  fix. The service data is reused within a request, not across requests.
- 2634b8c10ae adds the corresponding fixtures, summary cases and zone
  tests in rust/scripts/w25-other.
- 643beb63b6e follows ActiveSupport zone lookup on account and user
  updates and falls back to the account's zone for invalid profile zones.
  All six cases matched. An invalid profile zone exposed the mutation.
  805 examples in 40 files per mode. Rails failed two examples (OAuth
  and teacher registration). Rust passed both. Chrome lost its frame
  after eleven files_v2 examples and failed 43. All 54 passed unchanged
  in a new session.
- 26e20733992 adds private per-slot JWT configuration and blackout
  fixtures. 881ce3987d5 handles civil dates on the blackout write
  paths, including the missing ten days in 1582 and the libpq message
  on a Julian-only leap day. An ordinary 1400 date, 0001, 10000, the
  reform boundary, leap days, unauthorized and anonymous requests
  matched in all nine cases (six previously proxied). Accepting October
  5, 1582 produced a spurious row and a 201 instead of 422. Both modes
  passed 89 examples in six files. The final change after the gate was
  a write-safety comment identifying the diagnostic INSERT string.
- b225031c399 delivers delayed summaries for daily and weekly
  preferences. Reused the stored recipient, locale and time zone
  and the summary template where present. Covered announcements,
  discussions, calendar events and reservations, collaborations,
  conferences, memberships, page changes and comment notices. The
  clean post-split run matched all ten HTTP and row comparisons.
  Changing the event subject changed delayed_messages.name_of_topic.
  The check suite covered 2,363 examples in 70 files per mode.
  Eight Rust-mode failures passed unchanged on focused retries.
  The group clone example failed on its Rails retry. The assignment
  tray time field also failed with Rails alone in the JWT run.
- bda234aab0b raises the configured JWT key error when signing
  secure_params. Modules and topics that serialize no assignment
  still render. All 18 comparisons matched with absent and short
  keys. Requiring the key up front broke both otherwise valid
  responses. The serializer test targets passed cargo check after
  supplying the missing no_verifiers default on the topic fixture.
  Gate 2 ran 2,433 examples in 77 files per mode. The Rails run
  missed a peer review field. In Rust the two groups examples and
  the SpeedGrader sorting example passed on retry. A tray time
  reverted to its default, with both affected shared examples
  failing on retries in both modes. No tray spec edits retained.

## Remaining guards

The 40 initial literal matches across the paths in `before` are now
two, counting both halves of files moved by the web split. This net
change includes the auth and assignments-api contributions above.
The earlier count includes a comment and an enum declaration. No
matches remain in the assigned route families or in the DB crate.

- `web-core/src/shard.rs` still hands an existing foreign account ID to
  Switchman. The shell-dashboard worker owns multi-shard routing.
  Their wave 26 report documents the middleware that forwards these
  requests first. The accounts resolver calls `shard::local_id`, then
  loads accounts and policy facts on the default pool with explicit
  public schema queries. `Shards::connect` configures only that pool.
  Foreign account access needs the shard selected throughout DB and
  policy reads. Dropping the shard prefix could authorize a different
  local account. The jobs and streams work does not supply this.
- `web-core/src/time_parse.rs` retains `Invalid::Unmodeled`. Ruby
  accepts years outside chrono's range, including 262143, and some
  fit PostgreSQL. Returning nil or 500 for all such inputs changes
  Rails behavior. Calendar-groups also maps its recurrence limits
  (including pre-reform recurrence) to this variant. Removing it
  needs a shared wider date representation in calendar-groups,
  DB row types, pacing arithmetic and serializers. Blackout dates
  now accept positive years through chrono's limit, validate the
  Gregorian reform gap and distinguish Julian leap days on writes.
  BCE dates and Julian-only dates in pace calculations remain outside
  this work. Gate 1 compared creates, not every update or bulk error
  excerpt.

## Integration notes

Migrated the dirty tree with the split-web tool after the freeze,
rebuilt with the gate profile, and reran affected gates on slot 15.
The write-safety default checks only the router after the split.
I also checked touched web crates. Existing findings include page
error handling in web-core and the unrelated calendar preferences
action in web-groups. No new findings in changed code. No benchmark.
The cp25 route coverage table had zero rows with rust_registered=no
or a positive proxied_hits count. This is the prior traffic baseline,
not a claim that the two remaining guards can never be reached.
