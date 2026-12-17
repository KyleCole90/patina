# Wave 28 Switchman shard routing (pass 3)

Closed the remaining items from `w28-gaps-shard.md`:

- `daf65d7bf90`: routed section, term, account, attendance, linked
  observer, bulk enrollment, and enrollment notification writes across
  shards; added missing user shadow auto-creation on target shards;
  matched Rails `User#update_account_associations` on `Shard.default`
  and `after_create` vs `after_save` callback ordering.
- `397859155a0`: routed all explicit `public.` writes in `jobs` and
  `web` (`job_handlers/` and `cartridge/`), including newly landed
  cartridge importer paths.
- `061fb3a3eb1`: added `WriteScope` helpers and routed all remaining
  explicit `public.` write sites across 112 files in `canvas-db`.
- `76cbbbcfbdc`: routed 23 explicit `public.` writes introduced in
  concurrent misc job handlers (`populate_root_account`,
  `tii_migration`).

## Verification

- Explicit `public.` write inventory: 2,017 non-test sites across 154
  files at start (plus 41 added concurrently in `ebff5eec7c7` and
  `3f9e4e244b4` = 2,058 total routed) reduced to **0** across
  `rust/crates/` (keeping only `public.switchman_shards`, `COLLATE`,
  `OPERATOR`, and `::public.vector`).
- Two-server parity gate (slot 7, PostgreSQL 14 `w28-login-7:public`
  and `w28-postgres-7:campus7`, Redis DB 8, `--internal` network):
  40/40 HTTP requests, 0 proxies (`served="rust"`), 0 DB diffs, and 0
  writes to `remote:public` across all 7 scenarios: `admin` (13/13:
  sections, terms, accounts, attendance on `campus7`), `reverse`
  (8/8: remote user on local course), `observers` (6/6),
  `observers_reverse` (6/6), `bulk` (3/3), `notifications` (2/2:
  immediate invitation forward and reverse), and
  `notifications_summary` (2/2: daily summary forward and reverse).
  Rust started without precreated shadow users and created them itself
  (Rails used `save_shadow_record` after snapshot).
- Negative control: mutating `terms.rs` term creation to target shard
  `0` failed `SCENARIO=admin` with 5 failures (3 HTTP diffs, `error_reports`
  FK violation on shard 1, missing `remote_enrollment_terms` row);
  reverting restored 40/40 pass.
- `write-safety/check.py` reported 0 fallbacks after a write; 0 new
  `Fallback(` sites.
- Check-suite `both-modes.sh` on slot 7 (`enrollments_api_spec.rb`,
  `sections_api_spec.rb`, `terms_api_spec.rb`, `accounts_api_spec.rb`,
  `temporary_enrollment_pairings_api_controller_spec.rb`): identical
  pass/fail IDs vs external Rails (542 passing, 11 pending, 22
  external-mode failures in both), 603 `served="rust"`, 0 proxies.

## Remaining

- Explicit `public.` write sites in `rust/crates/` are at zero; future
  PRs should keep new SQL unqualified or inside `WriteScope`.
- Cross-shard read/join queries outside `shard_views.sql` and
  two-server HTTP/DB parity fixtures for non-enrollment domains
  (assignments, submissions, quizzes, discussions, files, inbox,
  grading, LTI, user merge/split, and background jobs) are not yet
  covered by two-server scenarios.
