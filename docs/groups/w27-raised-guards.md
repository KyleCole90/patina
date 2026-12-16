# Wave 27 raised guards (slot 7)

`Fallback(` in web-core api/raised.rs 4 → 0, auth.rs 2 → 0 and file_store.rs 1 → 0. Total 7 → 0.
- 2f24a64205f casts RecentFeedbackRow JSONB settings and StudentSubRow UUID to text for String fields.
  PostgreSQL described 3,599 of 3,671 SQL candidates. No further mismatches confirmed after review.
  This audit excludes dynamic SQL and cannot prove future decodes. Unexpected errors use ErrorReport and HTTP 500.
- 8ae857db307 locks libyaml-safer 0.3.0. 4c9200ab581 uses its events with Canvas class checks, binary, aliases,
  merges, complex keys, JSON errors and partial TimeWithZone reconstruction in raised::yaml.
  Value trees still lack cycles and arbitrary precision integers, cap nesting at 256 and copy aliases.
- 4c9200ab581 also shares PolicyFlags with Oak visibility, resolves rights and leaves only DB errors for
  masquerade. Added cache headers. 2ae18fcc9c4 records upload errors without replay and shares CORS headers.

## Evidence
- b674331b7fa adds `rust/scripts/yaml-compat/run.sh guards`. 22/22 HTTP and DB comparisons matched
  including outsider and anonymous requests after merging 084a5abd20c. Normalize generated UUID:canvas-lms GUIDs.
- 7 YAML tests (429 Psych cases), 15 core tests, flags and route table passed. Write safety passed.
- 74 files, 2,630 examples per mode. Rails had 3 gradebook failures, Rust 7 plus upload and RCE focus.
  Both modes passed unchanged gradebook reruns (15/15) and RCE (38/38). Upload passed 35/35 each
  with the page load wait in /scratch/wave27/raised-guards/assignments_student.patch for coordinator review.
- Rust suite logs show 14,667 Rust, 0 proxy. Removing upload CORS produced 0/1 matches as expected, then reverted.

| UTC 2026-12-16 | Ruby action lines | Rust lines added / removed | Main costs |
|---|---:|---:|---|
| 03:22–08:59 | 0 (shared guards) | 493 / 1,423 | cold build, Selenium and flaky cell lookups |
