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
* 2026-12-16 13:31–15:09 UTC. 9,026 migration source lines, 1,210 Rust
  lines. Build-slot waits dominated. Evidence in /scratch/wave27/tool-migrate.

## Populated migrations and worker follow-up

Lock 91810b1c1fe, fixture and comparison harness 5baffcda0fb, implementation
349e18cde31. The catalog is unchanged at 95/95 and the migration crate
has zero Fallback( sites before and after. The CLI remains opt-in.

* Compared isolated PostgreSQL copies with Rails rake, including full public
  schema, all rows, sequence states, exit status and migration order. The
  comparison validates types and relative job delays before normalizing
  generated identifiers, credentials, WAL locations and timestamps.
* Ten selected populated development migrations covered SAML, LTI overlays
  and keys, HTML cleanup, replacement attachments and asset links, enrollment
  state and the sub-assignment, parent submission and serialized versions.
  Separate inherited and forced-on LTI registration runs matched as well.
  Reversing access_is_current in the enrollment update failed the row diff
  on precisely that field. Restored the source and reran clean.
* Direct RAILS_ENV=production rake db:migrate matched 94 migrations with
  29 jobs on a fresh database and 23 migrations with 26 jobs on a populated
  one. Invoked the 26 jobs in order on separate clones with checkpoints
  enabled and disabled. Compared the resulting rows and queue to Rails,
  then repeated for the range jobs and a developer key tool update. The
  worker probe registered canvas_migrate::HANDLERS against jobs-core
  f94e4a07396. Its live drain processed 39 jobs with zero failures. Two
  future audit expirations and the Course and Submission domain callbacks
  stayed queued. The probe omitted other web modules.
* Interactive setup retried mismatched confirmations. Rails authenticated
  the Rust-created administrator and rejected an incorrect password.
  Production and test initial data matched their Rails counterparts. Key
  generation produced 128 hex characters, mode 0600 and stable repeat runs.
* Checked Redis invalidation while preserving an unrelated key. A private
  S3-compatible HTTP fixture validated signed uploads of nine Rails-matching
  files, ACL, cache headers, MIME types, repeat HEAD skips and local cleanup.
  A private LearnPlatform service verified signed requests and returned
  IDs for both tool models. No live CDN or LearnPlatform credentials used.
* Repeated from PostgreSQL template0 with no installed extensions, then
  with vector and pg_trgm in a separate installed schema. Both matched
  Rails. Checked actual extension namespaces in pg_extension.

The fixtures cover single-server local storage. Multi-server operation,
remote audit storage, and all combinations of account flags and LTI
deployments were not exercised. Web registration belongs to jobs-core.
No shared harness, deployment script or web code changed in this group.
Evidence is in /scratch/wave27/tool-migrate, including gates8.log.
