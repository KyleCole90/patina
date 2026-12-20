# Wave 33 HTTP smalls

Slot 14, base 6a90405dc60. Code and replay cases in 521df52f44d.

| Gate | Before | After |
|---|---|---|
| REST, 1,445 requests | 1,407 identical, 24 unordered, 13 known, 1 differ | 1,412 identical, 20 unordered, 13 known, 0 differ |
| Admin merge HTML and JSON | 5/6 | 6/6 |
| Course pacing, enrollment and section contexts | 18/18 | 18/18 |
| Assignment groups, section-only visibility | 2/2 | 2/2 |
| HTML structural replay | 87/87 at cp32 | 87/87 |
| Layout bytes, plain / classic / consent / consent with CDN | 11/13 each | 13/13 each |
| Fallback sites in touched files, after-write fallbacks | 0, 0 | 0, 0 |

The REST and layout baselines used the cp32-fix-rust binary.
The REST seed and recorded routes are the same for each run.
The REST comparison still reports the pre-existing progression id
swap and error report differences. PostgreSQL heap order still
varies. The existing unordered comparisons and 13 known cases are
unchanged. No new exceptions to the comparison were added.

## Findings

- The authorized JSON merge failure is an ArgumentError from
  ActionView looking for a layout. The exception page keeps the
  action title, account navigation and HTML content type. Rust
  records the stable error message prefix. Rails also includes a
  process-specific dump of its template resolver in error_reports.
- The serializer now uses the shared module visibility SQL for
  restricted assignments, projecting assignment and student pairs
  in one batch per course. Everyone assignments keep the group
  index shortcut and the direct serializer's roster behavior.
  The new paced student requests exercise both 403 paths.
- The layout replay checks for actual fixed-bottom, wizard,
  keyboard, OSS, Pendo and OneTrust markup. It also compares the
  profile consent link and image sources, and the entire
  /styleguide?format=json error page. The latter already matched.
  The assignments page exposed indentation differences around the
  prefetch script and student view button. Profile settings had an
  extra title newline and omitted the consent link and CDN host.
- Quiz Regrade Finished uses course_quiz_url in the email template,
  hence Message#default_url_options and HostUrl.protocol. Batch
  regrades now use the shared notification origin. The two remaining
  explicit default_host HTTP sites are the literal SAML entity ID
  and CourseProgress model URLs, as traced in w32-page-parity-2.
  Regrade email delivery over HTTPS and roster service icons were
  source-checked and compiled, without a dedicated live replay.

## Reproduction and controls

Use http-diff-api/replay.py with the extended seed and wave 32 routes.
For layout_bytes.py, pass --restore with SLOT and the JSON from
http-diff-html/run.sh. Mount http-diff-html/metrics.yml at
config/dynamic_settings.yml on both slot servers. Run the default
seed, then LAYOUT_VARIANT=classic and LAYOUT_VARIANT=consent. Repeat
consent with test.host in config/canvas_cdn.yml set to
https://cdn.example.invalid/. No external requests are needed.
The seed creates the student view user and manual courses account
before snapshotting so both sides use the same generated IDs.
The layout runs reported no differing DB rows.

The seven files covered profile settings and communications,
assignment menu tools and the assignment groups API. The check
suite selection passed 128/128 in Rust. Rails passed 127/128,
missing the profile upload option once. Full files ran 142 examples
per mode with 2 pending each, 11 shared failures and one additional
Rails failure in profile communications. No Rust-only failures.

G4 removed the saved merge title and disabled the profile consent
link. The API replay caught 1/6 and the consent layout replay caught
1/13, even with matching statuses. Both files were restored and
compared to the clean copies before submission. No spec patches.
