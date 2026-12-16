# Wave 27 formats and serializers

Slot 9, 2026-12-16 03:22 UTC to 23:16 UTC. Owned literal `Fallback(` lines fell from 4 to 0 (2 executable sites, 2 comments). No new crates.
- 386c2114f50 (+97/-0) shared page suffix helpers and streamed response errors.
- 2b11ddc7720 (+125/-43), 2e6580445fd (+7/-1), 41d7e6318e3 (+10/-2), 93099b57b1d (+65/-34) apply suffix rules after access checks and remove the shared rejection.
- ddcc9c0d4ac (+89/-20) and ccb359ce9cd (+23/-2) share projection queries and viewer-aware submission batches.
- 22799457440 (+242/-193) evaluates module item content, dates, viewer progress and file locks.
- 3c40228dbb0 (+815/-507) loads course attributes, assignment details, syllabus versions, grading standards and submission histories.
- 041d0151a03 (+588/-577) uses typed projection errors, resolves lock requests and preserves Psych values and Rails column errors.

## Verification

- Gate 1 compared 1,006 requests per server on restored public rows, including anonymous, unauthorized, student, observer and instructor requests. The cp26 binary proxied 212 of the first 288 suffix probes and 16 of 48 initial serializer probes. All 1,006 final requests matched with no proxy or unregistered routes.
- Compared status, redirects, content type, cache headers, parsed JSON or text and HTML title/headings/nonempty body. HTML comparisons covered structure and nonempty output. Compared public row dumps except volatile error request metadata, backtraces, randomized MIME hashes and new progression timestamps.
- Gate 2 ran 239 distinct check-suite files on both servers. Two other cp26 traffic files had no selected examples. No proxy or unregistered traffic. The final Rust build passed all 1,191 examples in the six course, assignment, module and submission API files on rerun.
- Both modes failed the same group drag test. Rails alone failed a blackout modal. Focused paired reruns passed after waits for quiz unload, grade cells, module removal, editor focus, the assign-to tray and calendar refresh, plus stable ordering for the gradebook expectation.
- Coordinator owns the Selenium patches in /scratch/wave27/formats-serializers/ (quiz-unload, grade-cell, assignment-waits, tray and calendar, each with .patch).
- Gate 4 caught the injected grade-summary 406 instead of 500 on three suffixes and missing course progression completion time. Reverted both and used the saved clean binary.
- Rechecked HTTP after merging upstream edits, including the wide grading-period helper. All 11 serializer library tests passed. The write-safety checker found zero fallbacks after writes.
- No owned proxy remains. Missing row and policy preloads are internal errors. The probes do not exhaust every possible stored value or third-party configuration.
