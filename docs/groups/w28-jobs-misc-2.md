# Wave 28: Remaining Miscellaneous Background Jobs (`jobs-misc (2)`)

## Summary

- **Continuation from**: [w28-jobs-misc.md](w28-jobs-misc.md) (`1de3794911f`, `0e58fee9be4`, `ceb19918caa`)
- **Handler port commit**: `3f9e4e244b4` (all **13** previously Rails-only misc job tags ported, registered, and gated)
- **Before / after Rails-only misc tags**:
  - **Before (`w28-jobs-misc.md`)**: 48 ported by `jobs-misc` + 1 landed by `jobs-sis-import` (`Pseudonym#ensure_global_lookup_record`) + **13 Rails-only** = 62 total
  - **Ported, registered, and gated by `jobs-misc (2)`**: **13 / 13 tags** (`misc::TAGS` now registers **61** unique tags)
  - **Remaining Rails-only misc tags**: **0**

## Implementation Highlights

1. **Pine OSS-disabled handlers (4 tags)** (`rust/crates/web/src/job_handlers/misc/pine_and_hooks.rs`, `rust/crates/core/src/yaml/job.rs`):
   - `Attachment#ingest_to_pine`, `Attachment#delete_from_pine_job`, `WikiPage#ingest_to_pine`, `WikiPage#delete_from_pine_job`.
   - Reproduces OSS Rails behavior where `lib/pine_client.rb` defines only `PineClient.enabled? => false` (no-op early return on non-Course / inactive / blank-body records; matching `NoMethodError` retry + `failed_jobs` rows when `PineClient` methods are invoked).
   - Added anonymous `!ruby/struct` decoding in `canvas_core::yaml::job::decode_job` (plus unit test `decodes_anonymous_ruby_struct`) for `Struct.new(:uuid, :global_id)` `null_user` arguments passed to `#delete_from_pine_job`.
2. **`Account#all_courses` (1 tag)** (`rust/crates/web/src/job_handlers/misc/pine_and_hooks.rs`):
   - Reproduces exact Rails worker behavior for `lib/feature_flags/hooks.rb:183`: no-op success on existing `Account` with 0 args, `RecordNotFound` drop on missing `Account`, and `ArgumentError` retry/`failed_jobs` on unexpected arguments.
3. **`DataFixup::PopulateRootAccountIdOnModels.*` (6 tags)** (`rust/crates/web/src/job_handlers/misc/populate_root_account.rs`, `populate_root_account_meta.rs`):
   - `run`, `populate_root_account_ids`, `fill_with_zeros`, `fill_nonexistent_associations_with_zeros`, `populate_root_account_ids_override`, `populate_root_account_ids_override_table`.
   - Generic schema-driven implementation querying `information_schema.columns` combined with verified static model/association metadata across all 77 models (including `EnrollmentState` PK `enrollment_id`, `Wiki` `has_one`, `ContentShare` `has_one :through`, `loose: true` `find_ids_in_ranges` stepping, and `delay_if_production` inline vs `n_strand: ["root_account_id_backfill", db_server_id]` scheduling).
4. **`Lti::AssetProcessorTiiMigrationWorker#perform` (1 tag)** (`rust/crates/web/src/job_handlers/misc/tii_migration.rs`, `rust/crates/web-lti/src/routes/lti/reg_services.rs`):
   - Full port including `Lti::Registration#new_external_tool` (`create_registration_external_tool`), `Lti::ToolProxy` YAML `raw_data` parsing, `asset_processor_tii_migration_extra_domains` domain validation, RS256 JWS signing via `Lti::KeyStorage.present_key` (`iss` defaulting to `https://canvas.instructure.com`), `Lti::AssetProcessor` / `Lti::Asset` / `Lti::AssetReport` migration, orphan proxy cleanup and subscription deletion, Ruby-quoted CSV attachment reports, SMTP delivery via `otp_mail::deliver`, and coordinator `FOR UPDATE` locking + consolidated bulk CSV/email reporting.
5. **`Turnitin::OutcomeResponseProcessor#process` (1 tag)** (`rust/crates/web/src/job_handlers/grading/tii_outcome.rs`, `rust/crates/web/src/job_handlers/misc.rs`):
   - `jobs-grading` landed `tii_outcome.rs` in `9452a3dafe7` covering `#new_submission` and `#update_originality_data`. Wired `#process` onto `grading::tii_outcome::perform`, handling both branches: missing submission falls through to `new_submission`, existing submission at `(assignment_id, user_id, uploaded_at || now)` runs `retrieve_lti_tii_score` via `Lti::ToolFinder.from_assignment` and enqueues `update_originality_data`.

## Verification & Gates

All gates ran on slot 9 (`canvas_test_9`, Redis DB `10`) against local `--internal` Docker network HTTP/SMTP doubles at `198.18.209.21` (zero external network sends), comparing every populated PostgreSQL table, disk artifacts, and full HTTP/SMTP double logs against dual Rails oracle runs (`rails1` / `rails2`):

- **Parity replay gates (Gate 1)**: **10 / 10 PASS** covering all **13 tags**:

| Gate Case | Tags Exercised | DB Tables | Network / Disk Parity | Result |
|---|---|---|---|---|
| `pine_all` | `Attachment#{ingest_to_pine,delete_from_pine_job}`, `WikiPage#{ingest_to_pine,delete_from_pine_job}` | 24 identical | N/A (`failed_jobs` + anonymous `!ruby/struct`) | PASS |
| `acct_all_courses` | `Account#all_courses` | 18 identical | N/A (ok, RecordNotFound drop, ArgumentError retry + `failed_jobs`) | PASS |
| `pop_root_direct` | `PopulateRootAccountIdOnModels.{populate_root_account_ids,fill_with_zeros,fill_nonexistent_associations_with_zeros}` | 26 identical | N/A | PASS |
| `pop_root_overrides` | `PopulateRootAccountIdOnModels.{populate_root_account_ids_override,populate_root_account_ids_override_table}` | 19 identical | N/A | PASS |
| `pop_root_run` | `PopulateRootAccountIdOnModels.run` | 21 identical | N/A | PASS |
| `tii_mig_no_dk` | `Lti::AssetProcessorTiiMigrationWorker#perform` (missing dev key) | 16 identical | HTTP/SMTP double logs identical | PASS |
| `tii_mig_single` | `Lti::AssetProcessorTiiMigrationWorker#perform` (full + orphan + reports) | 45 identical | RS256 JWS HTTP + SMTP email + MD5-exact CSV identical | PASS |
| `tii_mig_success` | `Lti::AssetProcessorTiiMigrationWorker#perform` (clean subaccount success) | 43 identical | RS256 JWS HTTP + SMTP email + MD5-exact CSV identical | PASS |
| `tii_mig_bulk_coord` | `Lti::AssetProcessorTiiMigrationWorker#perform` (multi-account coordinator + 500 error) | 40 identical | HTTP 500 + coordinator lock + consolidated CSV + bulk SMTP identical | PASS |
| `tii_outcome_process` | `Turnitin::OutcomeResponseProcessor#process` (`new_submission` + `retrieve_lti_tii_score`) | 27 identical | All 5 OAuth 1.0a HTTP requests + attachment identical | PASS |

- **Gate 4 (negative control)**: Mutated `tii_migration.rs` (`"cpf-migrated"` -> `"MUTATED_GATE4"`), rebuilt mutant binary, replayed `tii_mig_success`, and verified `compare.py` failed (`rc = 1`) pinpointing `lti_asset_processors.custom`. Restored clean source and clean binary and re-verified `tii_mig_success` passes (`43 tables identical` + HTTP/SMTP double logs identical).
- **Write-safety lint**: `python3 -B rust/scripts/write-safety/check.py` — 0 new HTTP fallback-after-write issues in modified files (the 2 static mentions in `tii_migration.rs` are internal `String`/`JobError` conversions inside a background job handler).
- **Unit tests**:
  - `cargo test --profile gate --target x86_64-unknown-linux-musl -p canvas-core --lib yaml::job` -> **PASS** (`1 passed; 0 failed`)
  - `cargo test --profile gate --target x86_64-unknown-linux-musl -p canvas-jobs --lib every_tag_has_one_owner` -> **PASS** (`1 passed; 0 failed`)
  - `cargo test --profile gate --target x86_64-unknown-linux-musl -p canvas-web --lib table_tests` -> **PASS** (`1 passed; 0 failed`)

## Remaining Work

**0 Rails-only misc job tags remain.** All 62 tags from the Wave 28 misc inventory are now owned by Rust (`61` in `misc::TAGS` + `1` in `jobs-sis-import`).
