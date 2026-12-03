# w16 auth-a

Slot 2. 2026-12-03 ~17:00 to ~18:45 UTC. Log: `/scratch/wave16-leftovers/auth-a/LOG.md`.

## Count
`Fallback(` in `routes/auth/`: **384 before (`c5f1a63fe3e`), 260 after (`2821fbc2125`)**.

## What changed
- `887fb607c24` (shared): `raised::db_err` moved from `routes/graphql/raised.rs`
  to `api/raised.rs`, so REST handlers can use it. graphql's `db_err` now calls
  `api::raised::db_err_as(e, "graphql: db error")` and keeps its reason.
- `2821fbc2125`: the 124 `"db error"` sites in `routes/auth` use
  `api::raised::db_err`. When Postgres raises, Rust answers the 500 and writes
  the ErrorReport. Rust-only errors still go to Rails under "db error".
  Gate scripts are in `rust/scripts/auth-a/`.

## Gates
- Gate 1 (`auth-a/gate1.sh`, slot 2, release musl build):
  `GET /api/v1/users/:id|self/user_generated_tokens` for self, an admin, an
  outsider and logged out. Plain: 5/5 identical. Forced (`access_tokens` renamed,
  Rails restarted): 5/5 identical, with `error_report_id` masked.
  Rust served all 10 requests.
  - ErrorReport rows: both servers wrote 3 with the same user, account,
    category and method.
  - The message differs. Rails writes `PG::UndefinedTable ... LINE 10:`, and
    Rust writes `PG::Error ... caused by`. The class label comes from the shared
    `after_write::classes`, which has no 42P01 entry. I didn't change that file.
  - I tried `communication_channels` first. It's a bad probe: Rails reads it
    during login (an outsider gets a 500), and the ErrorReport writer reads it too.
- Gate 2, check-suite ids, external and rust: auth_spec 34/34,
  communication_channels_api_spec 21/21, new_login/sign_in_page_spec 11/11,
  browser_operations/cdn_spec 1/1. No failures.
- Gate 4 (`/scratch/cargo/auth-a-neg`, with `raised_in_rails_too` disabled):
  the forced cases go to Rails. Rust served 7 of 10, against 10 of 10 with the
  real build.
  - Plain was 2/5 in that run. Gate 2 had just truncated the DB, so Rails
    recreated the default developer key at that point. A rerun with the real
    build gave 5/5 plain.
- write-safety `check.py`: 0.

## Left, and why (260)
- About 190 reasons appear only once: SAML/CAS/LDAP/OIDC provider flows, login
  page variants, pseudonym validations, OTP, and similar. Each needs its own
  Rails probe, and the check suite doesn't reach them. I didn't port them.
- "no session cookie key" (10): Rust has no session key configured. That's a
  deployment config gap, not a request case.
- "forbid_on_files_domain" (5): a test-host mismatch. This needs a probe of
  `HostUrl.is_file_host?` in test.
- "redis" (3 plus 2): Redis errors. Rails rescues some of them, so they need
  probing one at a time rather than `db_err`.
