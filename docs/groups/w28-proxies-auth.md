# Wave 28 auth

Direct proxy calls in web-auth fell from 23 to 0. Literal `Fallback(` sites stayed at 0.
- 7e1609e54cc shares the API parameter parser and Rails error reporting.
- fe59ef1b385 handles login provider selection, session tokens, voided sessions,
  OTP, OAuth and missing routes locally. The jobs endpoint remains test-only.
- 2aa6fa8b6ab extends the w25-auth-oidc gate with raw bodies and auth_requests.
  Run with EXTRA_SEED=w28.rb. Hidden CSRF masks vary on each render.

All 38 comparisons matched Rails HTTP, public database rows and Redis on slot 2.
All were Rust-served. The old 1 MiB cap broke all five oversized cases in gate 4.
Separate XHR probes confirmed 404s for the disabled jobs route and missing file.
The latter used a missing JSON path on Rails and an isolated public tree on Rust.
Bodies above 16 MiB receive 413. Rails parity above that cap and the voided
session branch were not verified.

Gate 2 covered 385 examples in 29 files. Rails failed 10 and Rust failed 2.
All 12 passed in both modes on retry with waits for the OAuth code and login headings.
The spec patch is in /scratch/wave28/proxies-auth/waits.patch for the coordinator.
The initial Rust run served 3,203 requests, including 235 auth and jobs requests.
After cookie and error-page fixes, all 105 examples in the 10 affected files
passed on Rust. All 527 requests were Rust-served. Write safety found no issues.

| UTC on Dec 16 | Auth group Ruby lines | Rust added / removed | Main delay |
| --- | --- | --- | --- |
| 13:36–16:23 | 10,311 | 194 / 282 | Build and commit queues |
