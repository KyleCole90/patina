# Wave 28 web-core request handling

175c6955836 handles method overrides, routing errors, API and pre-context rescue,
non-form bodies, upload rejection and locale/timezone selection in Rust.
Shared page, API and Respondus exits now use the same controller rescue.
4a1e6dc1555 removes the unused grading helper after 3c9ad3ab66e moved the callers.
Direct web-core forward_parts calls went from 20 to 2 to 1. Literal Fallback(
counts stayed 2 in web-core, 1 in changed files. No dependencies added.

- Live Rails controller routes matched 2,783 exactly and 69 by parameter, zero missing.
  Engine and static routes were outside this comparison.
- HTTP and database comparisons matched 23/23, all Rust, including unknown paths,
  LINK/UNLINK, malformed JSON, bad multipart and a 32 MiB + 1 non-form upload.
- Gate 2 covered 21 files with suite IDs for files_api and LTI. Rails passed
  1,835/1,840. Rust passed 1,839/1,840 and the missing gradebook cell passed
  on rerun. All 7,000 tagged requests ran in Rust.
- Gate 4 caught a 404 changed to 400. Write-safety found zero post-write exits.

page::finish still hands off unsupported contexts and serializers, including
scoped token includes, CAS/OIDC logout and voided sessions. The router still
permits static and possible Rails paths. Large multipart and API 413 responses,
enabled Respondus and individual pre-context API errors lack direct parity cases.
The browser sample does not cover every consumer of shared request handling.

| UTC Dec 16 | Ruby lines | Rust added / removed | Main waits |
| --- | --- | --- | --- |
| 13:36–19:31 | shared middleware, no route group | 256 / 147 | builds, Selenium, commit queue |
