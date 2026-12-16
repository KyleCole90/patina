# Wave 27 database migrations

Inventory 890466abb7e, locks 7d271a63d34 and 026cbebee09, CLI b0e53597b83.
New crate canvas-migrate uses existing workspace dependencies. Before, 95
Rails migrations and no Rust CLI. After, all 95 catalog entries match name,
version, phase and transaction flags. Fallback count 0 → 0. No web changes.
See ../../crates/migrate/README.md for the opt-in command. No harness switch.

* Isolated slot 10 runs matched 93 test migrations (52 predeploy, 41
  postdeploy) and 94 development migrations. Compared exit, stdout migration
  order, complete 41,484-line schema dumps, gate_db rows including metadata,
  sequences and nine theme files. Normalized pg_dump nonces, creation/update
  timestamps, generated UUIDs and corresponding LTI GUIDs. Rails prints
  extra per-statement logs, warnings and startup details.
* Both cross-runs applied zero migrations. Rails boot can initialize
  encryption_key_hash and advance the shard sequence. Seven populated
  permission/icon migrations matched all rows with that sequence difference.
* Secondary Switchman schema, metadata and dummy account matched. Fresh
  test prepare and initial_setup matched including 93 notifications and
  four reports. Lock contention, stale baseline, failed DDL and nonempty
  test checks rejected. Mutation of the dummy name failed the row diff.
* Remaining work includes production queues, cache/CDN effects, interactive
  administrator and security-key setup. Only the local developer installer
  uses these setup prompts. Populated LTI, SAML, HTML, enrollment, attachment
  and submission callback effects need further fixture comparisons before
  deployment. The generated DDL assumes the slot's extension layout.
* 2026-12-16 13:31–15:09 UTC. 9,026 migration source lines, 1,210 Rust
  lines. Build-slot waits dominated. Evidence in /scratch/wave27/tool-migrate.
