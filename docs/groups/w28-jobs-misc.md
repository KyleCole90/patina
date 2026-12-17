# Wave 28: Unowned Miscellaneous Background Jobs (`jobs-misc`)

## Summary

- **Inventory commit**: `1de3794911f` ([w28-jobs-misc-inventory.md](w28-jobs-misc-inventory.md))
- **Handler port commit**: `0e58fee9be4` (48 background job tags under `rust/crates/web/src/job_handlers/misc/`)
- **Before / after unowned misc job tags**:
  - **Initial unowned inventory**: 61 tags (+ 1 companion bulk YouTube conversion tag `YoutubeMigrationService.perform_all_conversions` = 62 total)
  - **Ported, registered, and gated by `jobs-misc`**: **48 tags** across 11 modules (`misc/{http,files,tags,data_fixup,brand,links,youtube,smart_search,kaltura,fixup_iframes,fixup_media,support_fixers}.rs`)
  - **Landed by sibling worker during Wave 28**: **1 tag** (`Pseudonym#ensure_global_lookup_record`, landed by `jobs-sis-import` in `ea219c21515`)
  - **Remaining Rails-only**: **13 tags** (4 OSS-disabled Pine stubs, 1 upstream Rails bug, 1 Turnitin outcome entrypoint pending `jobs-grading`'s Turnitin module, 1 external Turnitin 1,143-line CPF migration worker, and 6 legacy 2020 ActiveRecord-introspection schema backfill tags; all documented with concrete reasons below).

## Verification & Gates

All gates ran against slot 9 (`canvas_test_9`, Redis DB `10`) on copies of identical seeded DB state, comparing every populated PostgreSQL table (plus files on disk and all outbound HTTP/Studio/Kaltura/Bedrock requests against local `--internal` network doubles; zero external network sends):

- **Parity replay gates (Gate 1)**: **29 / 29 PASS** covering all **48 ported tags**:
  - All populated PostgreSQL tables match Rails 100% (`rails1` vs `rails2` variance detection, zero unexpected diffs).
  - Disk artifact parity: `Attachment#create_thumbnail_size` writes an exact 342-byte `128x128` PNG (`tiny_thumb.png`) matching Rails byte-for-byte with ImageMagick 6.
  - Outbound HTTP double parity: `CanvasHttp.post`, `CanvasHttp.delete`, `Lti::LogoutService::Runner#perform`, `CourseLinkValidator.process` (HEAD/GET 200/405/404/500 fallback), `YoutubeMigrationService` Studio JWT POST, `MediaObject.add_media_files` (pending & ready Kaltura bulk upload + follow-up `MediaObject#retrieve_details_ensure_codecs`, all 30 HTTP requests identical), and `SmartSearch` AWS Bedrock SigV4 `cohere.embed-multilingual-v3` requests match Rails identically.
- **Gate 4 (negative control)**: Mutated `DataFixup::ClearFeatureFlags.run` (`request_id = "MUTATED_GATE4"`), rebuilt mutant binary, replayed `clear_ff`, and verified `compare.py` failed (`rc = 1`) pinpointing the exact column diff on `auditor_feature_flag_records_2026_12`. Reverted mutation, deleted mutant binary, and re-verified clean binary passes (`17 tables identical`).
- **Write-safety lint**: `python3 rust/scripts/write-safety/check.py` -> `0 fallback(s) after a write`.
- **Unit tests**:
  - `cargo test --profile gate --target x86_64-unknown-linux-musl -p canvas-web --lib table_tests` -> **PASS** (`1 passed; 0 failed`)
  - `cargo test --profile gate --target x86_64-unknown-linux-musl -p canvas-jobs --lib every_tag_has_one_owner` -> **PASS** (`1 passed; 0 failed`)

## Ported Tags & Gate Matrix (48 tags)

| Module | Tags | Gate Case(s) | Result |
|---|---|---|---|
| `misc/http.rs` | `CanvasHttp.post`, `CanvasHttp.delete`, `AiExperiences::Jobs::AiExperienceProvisionJob.provision_account_for_ai_experiences`, `CourseProgress.dispatch_live_event`, `Lti::LogoutService::Runner#perform` | `http_post`, `http_delete`, `ai_provision_off`, `cprog_live`, `lti_logout` | PASS (DB + HTTP double; `ai_provision_off` matches exact `failed_jobs` error) |
| `misc/files.rs` | `Attachment.destroy_files`, `Attachment#create_thumbnail_size` | `destroy_files`, `thumbnail` | PASS (21 & 18 tables + 342-byte `tiny_thumb.png` on disk) |
| `misc/tags.rs` | `DifferentiationTag::Jobs::Workers::TagOverrideConverterWorker.perform` | `diff_tags` | PASS (29 tables incl. `assignment_overrides`, `scheduled_smart_alerts`, `versions_0`) |
| `misc/data_fixup.rs` | `DataFixup::ClearFeatureFlags.run`, `DataFixup::UpdateDeveloperKeyScopes.run_on_range`, `DataFixup::RecalculateSectionOverrideDates.run_for_shard` | `clear_ff`, `dk_scopes`, `recalc_sec` | PASS (17, 17, 23 tables + Gate 4 mutant caught on `clear_ff`) |
| `misc/brand.rs` | `BrandConfigRegenerator.process_sync` | `brand_regen` | PASS (18 tables; bit-exact MD5 + `canvas_migrate::brand::save_files`) |
| `misc/links.rs` | `CourseLinkValidator.process` | `link_valid`, `link_valid_ext` | PASS (25 & 17 tables + all 6 HEAD/GET HTTP double requests) |
| `misc/youtube.rs` | `YoutubeMigrationService.{scan,perform_conversion,perform_selected_conversions,perform_all_conversions}` | `yt_scan`, `yt_convert_nostudio`, `yt_convert_studio` | PASS (25, 20, 21 tables + Studio JWT HTTP double + `versions_0`) |
| `misc/smart_search.rs` | `SmartSearch.{index_course,delete_old_embeddings}`, `{Assignment,DiscussionTopic,Announcement,WikiPage}#generate_embeddings` | `smart_search_del`, `smart_search_embed`, `smart_search_index` | PASS (30, 32, 32 tables + Bedrock SigV4 HTTP double + `courses.settings` version) |
| `misc/kaltura.rs` | `MediaObject.add_media_files` | `kaltura_unconf`, `kaltura_bulk_pending`, `kaltura_bulk_ready` | PASS (18, 20, 21 tables + all Kaltura bulk & follow-up HTTP requests) |
| `misc/fixup_iframes.rs` | `DataFixup::AddMediaDataAttributeToIframes.update_active_records`, `DataFixup::AddMediaIdAndStyleDisplayAttributesToIframes.update_active_records`, `DataFixup::SetSizingForMediaAttachmentIframes.{update_active_records,update_dataset}` | `fixup_iframes` | PASS (21 tables) |
| `misc/fixup_media.rs` | `DataFixup::AddAttachmentAssociationsToAllAssets.{process_calendar_event_children_batch,process_discussion_topic_children_batch}`, `DataFixup::CreateMediaObjectsForMediaAttachmentsLacking.{main_fix_method,extract_attachment_ids_and_fix}`, `DataFixup::ReplaceMediaObjectLinksForMediaAttachmentLinks.{update_active_records,update_dataset}`, `DataFixup::GetMediaFromNotoriousIntoInstfs.fix_these`, `DataFixup::ImportInstfsAttachments.run` | `fixup_assoc`, `fixup_mo_links`, `fixup_notorious_noop` | PASS (25, 25, 17 tables + `versions_0` on wiki rewrites) |
| `misc/support_fixers.rs` | All 12 `SupportHelpers::*#monitor_and_fix` fixers (`AssetProcessorNoticeResubmission`, `AssetProcessorDiscussionNoticeResubmission`, `PlagiarismPlatform::ServiceAppender`, `AssignmentResubmission`, `SubmissionLifecycleManage::CourseFixer`, `Tii::{MD5Fixer,Error2305Fixer,ShardFixer,AssignmentFixer,StuckInPendingFixer,ExpiredAccountFixer,LtiAttachmentFixer}`) | `support_fixers`, `support_tii_empty` | PASS (24 & 27 tables) |

## Remaining Rails-Only Sites (Re-Grep Audit)

Re-grepping `app/`, `lib/`, `config/`, and `gems/` against all registered Rust tags on `rust-port` (native `canvas-jobs` + `canvas_migrate::HANDLERS` + all `job_handlers/*` areas including `misc`) leaves 13 unowned misc tags on Rails, each for a concrete reason:

| Site | Tag | Concrete Reason |
|---|---|---|
| `app/models/attachment.rb:2704` | `Attachment#ingest_to_pine` | OSS-disabled: `lib/pine_client.rb` defines only `PineClient.enabled? => false`; private plugin required to enqueue or execute. |
| `app/models/attachment.rb:2727` | `Attachment#delete_from_pine_job` | OSS-disabled (`PineClient.enabled? => false`). |
| `app/models/wiki_page.rb:762` | `WikiPage#ingest_to_pine` | OSS-disabled (`PineClient.enabled? => false`). |
| `app/models/wiki_page.rb:812` | `WikiPage#delete_from_pine_job` | OSS-disabled (`PineClient.enabled? => false`). |
| `lib/feature_flags/hooks.rb:183` | `Account#all_courses` | Upstream Rails bug: chains `.find_ids_in_ranges` directly onto the `Delayed::Job` returned by `delay_if_production`. |
| `app/controllers/lti_api_controller.rb:170` | `Turnitin::OutcomeResponseProcessor#process` | Thin dispatcher to `#new_submission` / `Submission#retrieve_lti_tii_score`; depends on `jobs-grading`'s Turnitin outcome module (`tii_outcome.rs`), not yet merged on `rust-port` at handoff. |
| `app/controllers/lti/asset_processor_tii_migrations_api_controller.rb:107` | `Lti::AssetProcessorTiiMigrationWorker#perform` | 1,143-line one-off LTI 1.1-to-1.3 Turnitin CPF migration worker invoking external Turnitin `/api/migrate` endpoints, JWS signing, consolidated CSV email reports, and coordinator locks. |
| `lib/data_fixup/populate_root_account_id_on_models.rb:234,237,240,249,261,585` | `DataFixup::PopulateRootAccountIdOnModels.{run,populate_root_account_ids,fill_with_zeros,fill_nonexistent_associations_with_zeros,populate_root_account_ids_override,populate_root_account_ids_override_table}` (6 tags) | Legacy 2020 one-off schema backfill dynamically introspecting `ActiveRecord::Reflection` across ~70 models; zero runtime application callers. |
