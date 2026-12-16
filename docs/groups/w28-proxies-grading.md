# Wave 28 grading proxies

Direct proxy calls in web-grading fell from 15 to 0. Literal `Fallback(` stayed at 0.
- d23fc9c5d2f preserves HTML bootstrap data on routing 404s for unknown extensions.
- 3c9ad3ab66e uses the shared upload filters, routing rescue and outcome delete paths.
  Course and account HTML deletes redirect with a flash notice. No new dependencies.

## Verification

- Slot 4 HTTP and database comparison passed 26/26, all served by Rust.
  Cases cover routing errors, missing CSRF, pending OTP, malformed multipart and JSON,
  non-form requests, raw bodies over 16 and 512 MiB, authorization and HTML deletes.
  Oversized cases used octet streams. Parsed uploads retain their existing size limits
  and return 413 above them. Oversized multipart parity was not measured.
- The 14 check-suite files ran 351 examples. Rails passed 349. Grade detail
  [1:2:1:8] and [1:2:2:3] could not find a grid cell. Rust passed 342 initially,
  then 9/9 on isolated reruns. All 102 requests to touched handlers ran in Rust.
  Selenium used the build before the two HTML corrections, covered by the final HTTP run.
- The gate 4 mutation changed the course redirect to /incorrect. The Location
  comparison failed as expected. Clean source hashes matched after reversal.
- Grading cargo check passed. Write safety found zero fallbacks after writes.
  The proxies-core worker owns removal of the unused shared proxy helper.

| UTC on 2026-12-16 | Ruby group LOC | Rust diff | Main delay |
| --- | --- | --- | --- |
| 13:36–19:24 | gradebook 5,848 and outcomes-rubrics 11,154 | +82 −153 | Build slots and DB checkpoints |
