# SIS import follow-up: cross-root, global lookups, temp pairings, multi-term, streaming ZIP and two-server Switchman

Slot 15 (single-server `canvas_test_15` plus isolated two-server Switchman
PostgreSQL + `postgres_fdw` fixture `w28-sis-login-15` / `w28-sis-remote-15`).
No HTTP handler changed, zero `Fallback(` occurrences introduced, zero
external sends (local loopback doubles only).

## Commits

| Commit | Change |
| --- | --- |
| `ea219c21515` | Cross-root login/enrollment/admin resolution, global lookup enqueue + DynamoDB sync worker, temporary enrollment pairings, multi-term cleanup |
| `c580a592e32` | Stream ZIP/CSV processing on disk (`files.rs`, `csv_file.rs`), route SIS imports via `env.login_pool()` with global shard IDs, fix imported section `default_section` parity, and gate two-server Switchman + FDW SIS imports |

## Closed limits

1. **Cross-root login resolution** (`identity.rs`, `enrollment.rs`):
   - Resolves CSV `root_account` through `sis_cross_root_accounts` (defaulting
     to `None` as OSS Canvas `root_account_from_id` does), checks cross-root
     usable logins (`SisPseudonym.for(..., type: :implicit, require_sis: false)`),
     sequential `existing_user_id` / `existing_integration_id` /
     `existing_canvas_user_id` lookup with Ruby `to_i` coercion and mismatch
     diagnostics, `authentication_provider_id` login scoping, and
     `integration_id` conflict warnings.
   - Gated against Rails (`crossroot` and `crossroot_mapped` fixtures) across
     28 public tables, `delayed_jobs`, `sis_batch_errors` (`row_info` format
     matching Rails `add_*` vs `process_batch`), and error attachments.
   - Negative control: deleting `sis_cross_root_accounts` from `crossroot_mapped`
     failed `import_matches_rails_rows_and_files` (`account_users` 0 vs 1).

2. **Global lookup synchronization** (`global_lookups.rs`, `sis_accounts.rs`,
   `identity.rs`):
   - Reads `global_lookups.yml` from dynamic settings (`private` tree,
     `ddb_table_name`), defaulting disabled in OSS Canvas.
   - Enqueues `Pseudonym#ensure_global_lookup_record(force: ...)` on pseudonym
     writes and `change_sis_id` when enabled, and executes signed DynamoDB
     `PutItem` / `DeleteItem` calls in the Rust worker.
   - Gated against a local loopback HTTP DynamoDB double
     (`global_lookups_enqueue_and_dynamodb_sync`: verifies YAML handler parity,
     3 `PutItem` calls for `unique_id`/`sis_user_id`/`integration_id`, and 3
     `DeleteItem` calls on soft-delete) while all 8 disabled-default Rails
     oracles confirm zero jobs enqueued.

3. **Temporary enrollment pairings** (`enrollment.rs`, `tags.rs`):
   - Enforces the `:temporary_enrollments` feature flag, validates provider
     existence, self-pairing, required start/end dates, `start_date < end_date`,
     and active provider course enrollment, creates `temporary_enrollment_pairings`
     rows, scopes `deleted_last_completed` and existing-temp lookup by
     `temporary_enrollment_source_user_id`, clears temp pairing fields when
     restoring as a regular enrollment, and expires past-end-date temp
     enrollments.
   - Gated against Rails (`temp` and `temp_disabled` fixtures) across 28 public
     tables including `temporary_enrollment_pairings` and `sis_batch_errors`.
   - Negative control: disabling `:temporary_enrollments` on `temp` failed
     `import_matches_rails_rows_and_files` on error attachment MD5 and pairings.

4. **Multi-term cleanup** (`cleanup.rs`):
   - Supports `multi_term_batch_mode` across all terms created/touched by the
     batch, empty-header CSVs, all three `batch_mode_enrollment_drop_status`
     values (`deleted`, `completed`, `inactive`), already-in-target-state rows
     untouched, cascading course deletions, `(course_id, id)` rollback ordering,
     and aborting with `"Terms not found. Terms must be included with multi_term_batch_mode"`.
   - Gated against Rails (`multiterm`, `mt_completed`, `mt_inactive`,
     `mt_missing`).
   - Negative control: clearing `multi_term_batch_mode` on `multiterm` failed
     `import_matches_rails_rows_and_files` (`courses 14801 workflow_state`:
     `claimed` vs `deleted`).

5. **ZIP entries streamed instead of buffered** (`files.rs`, `csv_file.rs`,
   `import.rs`, `parallel.rs`):
   - Streams ZIP extraction in 64 KiB chunks into RAII temp directories with
     flat safe filenames while enforcing `CanvasUnzip::default_limits`
     (100x size limit capped at 50 GiB, 100k file limit, symlink/traversal
     rejection), reads central-directory sizes before decompression, streams
     MD5 hashing and attachment writes, streams CSV UTF-8/quote validation,
     deduplication, password column filtering, segment reading, and diff ZIP
     writing.
   - Matches Rails' attachment creation order for extracted ZIP entries
     (including non-CSV entries before `"Skipping unknown file type"`) and
     `attachment_fu.rb` MD5 deduplication via `root_attachment_id`.
   - Gated against Rails (`zip_stream` fixture: multi-CSV ZIP with `__MACOSX`,
     `.DS_Store`, `readme.txt`, `users_filtered.csv`, `root_attachment_id=2372`,
     and ZIP remaster + diff) plus unit tests (`streaming_md5_matches_in_memory`,
     `streams_zip_entries_to_disk_and_enforces_limits`).
   - Negative control: flipping 1 byte of `zip_multi.zip` on disk caused the
     streaming MD5 integrity check to fail (`Failed(162)` vs `Completed`).

6. **Two-server Switchman fixture** (`two_server.rb`, `worker.rs`,
   `sis_accounts`, `courses/sections.rs`, `teaching.rs`):
   - Isolated two-server PostgreSQL setup (`w28-sis-login-15` shard 1 default
     `database_server_id=test` + `w28-sis-remote-15` shard 2
     `database_server_id=remote15`, mapped via `CANVAS_DATABASE_URL_remote15`
     with `postgres_fdw` foreign schema `canvas_fdw_2`).
   - Routes control-plane settings, shard lookup, and follow-up job enqueues
     through `env.login_pool()` with global shard IDs for attachment namespaces,
     error filenames, strands, and singletons; fixed newly imported sections to
     leave `default_section` unset (`NULL`), matching Rails `SectionImporter`.
   - Gated against Rails (`two_server_sis_import_matches_rails`) through live
     `worker::run_in_pool(..., 20, 20)` shard-2 claiming across 17 remote
     tables, login `delayed_jobs`/`failed_jobs`, all 13 attachments (including
     diffed ZIP and global-prefixed error CSV), and live FDW reads through
     `canvas_fdw_2.courses` (`id = 20_000_000_000_001`).
   - Negative control: changing `switchman_shards.database_server_id` for shard
     2 to `'wrong'` failed `two_server_sis_import_matches_rails` (`expected
     shard-2 SisBatch.process_all_for_account job to be claimed`); restoring
     `'remote15'` passed cleanly (0.20s).

## Remaining limits

- External integrations outside Canvas (external S3/remote object storage,
  external notification delivery, live AWS DynamoDB) were tested with local
  files and loopback doubles rather than external endpoints.
- Production retry timing, concurrent worker races, cache effects, and Ruby
  exception backtraces on restore failure remain outside this replay harness.
- Cross-shard user references on two-server fixtures require Switchman's
  multi-shard migration schema without local `users` foreign-key constraints
  (same-shard cross-root resolution is gated by `crossroot_mapped`).
