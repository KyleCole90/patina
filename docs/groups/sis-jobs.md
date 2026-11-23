# Route group `sis-jobs`

**Ported (27 of 28 routes full + 1 partial):** `progress#show`; `jobs#index` (JSON `?only=running|tags|jobs` on `/api/v1/jobs` & `/jobs_v1`), `#show`, `#batch_update`; `jobs_v2#grouped_info`, `#list`, `#search`, `#lookup`, `#manage`, `#unstuck` (sync + async via `canvas_jobs::ruby`), `#requeue`, `#throttle_check`, `#throttle`; `sis_api#sis_assignments` (courses & accounts); `sis_imports_api#index`, `#show`, `#importing`, `#create` (multipart, raw upload, `pre_attachment` via `file_store`, `SisBatch::Work` enqueue via `canvas_jobs::ruby`, `/api/v1/accounts/:id/sis_imports` & `/accounts/:id/sis_imports`), `#abort`, `#abort_all_pending`, `#restore_states`; `sis_import_errors_api#index` (account & import).
**Not ported (HTML only):** `GET /jobs_v1` HTML page (`jobs#index HTML page (site_admin layout)`); `AccountShell` does not render `site_admin` layouts.
**Fallbacks (named):** `jobs#index HTML page (site_admin layout)`, `jobs_v1 unauthenticated browser route`, `Account.default creation`, `jobs2 ActionController::BadRequest` (missing `term` `ErrorReport`), cross-shard/non-numeric IDs, unported `Progress` context types, `sis_assignments student_overrides`, `lti2 post_grades message handler`, `sis_import` SIS-ID `batch_mode_term_id` / >128-char `diffing_data_set_identifier` / invalid `import_type`.

## Gates
Build verified on `a425802a114` (full multi-group route table; `cargo test -p canvas-web --lib table_tests` passed on `335f7748773`; `/health_check` 200).
1. **HTTP parity** (`rust/scripts/sis-jobs/http_diff.sh`, slot 3): 190 of 190 reads and 35 of 35 writes (responses + `delayed_jobs`, `failed_jobs`, `sis_batches`, `attachments`, `progresses` rows) identical, 0 differ. Normalized: IDs, timestamps, random `uuid`/`verifier`/upload tokens, `error_report_id`, `tmp_strand_*`, and `Progress <ID>` in job YAML. Rust served 362 of 370 requests (97.8%; 8 named fallbacks: 4 unauth browser `/jobs_v1*`, 4 missing-`term` 400s).
2. **Check suite** (`rust/scripts/sis-jobs/run_gate2.sh`, slot 3, 10 files, 144 check-suite examples; Rust vs Rails-only in one session): `jobs_v1_api` 6/6 vs 6/6, `jobs_v2_api` 47/47 vs 47/47, `progress_api` 3/3 vs 3/3, `sis_api` 13/13 vs 13/13, `sis_import_errors_api` 2/2 vs 2/2, `sis_imports_api` 45/45 vs 45/45, `site_admin_jobs` 13/13 vs 13/13, `account_admin_sis_imports` 2/2 vs 2/2, `offline_contents` 6/6 vs 6/6, `manage_new_groups` 7/7 vs 7/7. 0 failures in either mode.
3. **Served by Rust** during Gate 2: 219 of 236 `sis-jobs` requests (92.8%; 219 of 222 non-HTML = 98.6%). Fallbacks: `jobs#index HTML page (site_admin layout)` 14, `Account.default creation` 3.
4. **Negative control:** forcing `workflow_state` to `"broken"` in `sis_imports.rs` failed 5 examples in `spec/apis/v1/sis_imports_api_spec.rb` (`:92`, `:675`, `:736`, `:781`, `:995`). After revert and restore, 45/45 pass.

## Cost
| | |
|---|---|
| Wall clock (UTC) | 2026-11-23T22:37:35Z to 2026-11-23T23:41:00Z (1h03m) |
| Ruby lines covered | 3,905 (2,042 code), per `route-groups.md` |
| Rust added | 4,832 total (`db` 1,764, `routes/sis_jobs` 3,068; wave-3 delta `+958/-82`); scripts 650 |
| Commits | Wave 2: `1ef13fd75aa`, `91bff5a1a97`; Wave 3: `bf7e0c5e947`, and this report |
| Shared-layer changes | None |

**What slowed me:** Shared checkout had uncommitted edits from other workers and `HEAD` briefly carried compile errors in other groups (`courses` `sqlx::`, `modules` `HeaderValue`, `serializers/enrollment`), so builds ran in private worktree `/scratch/wt/sis_jobs` on `a425802a114` (latest green full-table commit) with a worktree-only `sqlx` re-export for `courses`. `canvas-web` lacked `sqlx` in non-dev deps (`canvas_db::PgConnection` needed in `--release`), and `sis_imports` user serialization needed `user_json_in_account` to include SIS/login fields.
