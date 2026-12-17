# Wave 28 misc jobs inventory at 7ab3b48b81f

Full scan of `app/`, `lib/`, `config/`, and `gems/` (excluding `spec/`,
`test/`, `gems/canvas_jobs`, `gems/inst-jobs`, `gems/rubocop*`) for `.delay`,
`delay(`, `delay_if_production`, `send_later*`, `perform_later`,
`handle_asynchronously`, `Delayed::Job.enqueue/create`, `Progress#process_job`,
and `ActiveJob` subclasses found 383 sites across 156 Ruby files (zero
ActiveJob subclasses).

Cross-referencing against all 279 tags already on `rust-port` at `7ab3b48b81f`
plus active Wave 28 workers (`jobs-grading`'s 184-tag list in
`/scratch/wave28/jobs-grading/tags`, `jobs-periodic`'s 5 pending tags,
`jobs-messaging-2`'s 5 pending tags, `jobs-courses-2`'s export/migration/master-course
tags, and `canvas_migrate::HANDLERS`'s 13 `CanvasOperations::DataFixup`
subclasses and 17 helper/fixup tags) leaves the unowned sites below for
`jobs-misc`.

Key notation: `N` = `n_strand`, `S` = `strand`, `U` = `singleton`, `—` = none.
`CS` = check-suite spec file count mentioning the class/method (0 = not
directly hit by check suite; `?` = indirect/unmeasured).

## 1. Handoff from jobs-grading + LTI / AI / LiveEvents (4 tags)

| Site | Tag (receiver & method) | Key | CS |
|---|---|---|---|
| `lib/feature_flags/hooks.rb:154` | `AiExperiences::Jobs::AiExperienceProvisionJob.provision_account_for_ai_experiences` | U `ai_experience_provision:<uuid>` (overwrite) | 0 |
| `lib/canvas/live_events_callbacks.rb:184` | `CourseProgress.dispatch_live_event` | U `course_progress_course_<course>_user_<user>` (overwrite) | 1 |
| `app/services/lti/platform_notification_service.rb:128` | `CanvasHttp.post` | S `lti_platform_notification_service_development` | 0 |
| `lib/lti/content_item_util.rb:40` | `CanvasHttp.post`, `CanvasHttp.delete` | — | 0 |

## 2. Core application & LTI jobs (14 tags)

| Site | Tag (receiver & method) | Key | CS |
|---|---|---|---|
| `app/models/lti/logout_service.rb:100` | `Lti::LogoutService::Runner#perform` | — | 1 |
| `app/controllers/lti_api_controller.rb:170` | `Turnitin::OutcomeResponseProcessor#process` | — (max 14) | 0 |
| `app/controllers/lti/asset_processor_tii_migrations_api_controller.rb:107` | `Lti::AssetProcessorTiiMigrationWorker#perform` | S `tii_migration_account_<global_id>` | 0 |
| `lib/file_in_context.rb:30` | `Attachment.destroy_files` | — | 0 |
| `app/models/attachment.rb:291` | `Attachment#create_thumbnail_size` | U `attachment_thumbnail_<global_id>_<suffix>` | 0 |
| `app/models/attachment.rb:469` | `MediaObject.add_media_files` | — (max 5) | 0 |
| `lib/brand_config_regenerator.rb:35` | `BrandConfigRegenerator.process_sync` | U `brand_config_regenerate_for_<root>` | 0 |
| `lib/course_link_validator.rb:37` | `CourseLinkValidator.process` | — | 2 |
| `app/services/differentiation_tag/jobs/workers/tag_override_converter_worker.rb:23` | `DifferentiationTag::Jobs::Workers::TagOverrideConverterWorker.perform` | — (max 3) | 0 |
| `app/services/youtube_migration_service.rb:78` | `YoutubeMigrationService.scan` | N `youtube_embed_scan_<course>` | 0 |
| `app/services/youtube_migration_service.rb:233` | `YoutubeMigrationService.perform_conversion` | N `youtube_embed_convert_<course>_<key>` | 0 |
| `app/services/youtube_migration_service.rb:260` | `YoutubeMigrationService.perform_selected_conversions` | N `youtube_embed_bulk_convert_<progress>` | 0 |
| `lib/sis/change_sis_id_importer.rb:104` | `Pseudonym#ensure_global_lookup_record` | — | 0 |
| `lib/feature_flags/hooks.rb:183` | `Account#all_courses` (Rails bug: chains `.find_ids_in_ranges` on `Delayed::Job`) | N `rollback_assignment_states/<account>` | 0 |

## 3. Smart Search embeddings (6 tags)

| Site | Tag (receiver & method) | Key | CS |
|---|---|---|---|
| `lib/smart_search.rb:186` | `SmartSearch.index_course` | U `smart_search_index_course_<course>` | 1 |
| `lib/smart_search.rb:206` | `SmartSearch.delete_old_embeddings` | — | 1 |
| `lib/smart_searchable.rb:86` | `Assignment#generate_embeddings` | — | 1 |
| `lib/smart_searchable.rb:86` | `DiscussionTopic#generate_embeddings` | — | 1 |
| `lib/smart_searchable.rb:86` | `Announcement#generate_embeddings` | — | 0 |
| `lib/smart_searchable.rb:86` | `WikiPage#generate_embeddings` | — | 1 |

## 4. Pine / Horizon search stubs (4 tags, disabled in OSS)

| Site | Tag (receiver & method) | Key | CS |
|---|---|---|---|
| `app/models/attachment.rb:2704` | `Attachment#ingest_to_pine` | N `horizon_file_ingestion/<root>`, U | 0 |
| `app/models/attachment.rb:2727` | `Attachment#delete_from_pine_job` | N `horizon_file_deletion/<root>`, U | 0 |
| `app/models/wiki_page.rb:762` | `WikiPage#ingest_to_pine` | N `horizon_wiki_ingestion/<root>`, U | 0 |
| `app/models/wiki_page.rb:812` | `WikiPage#delete_from_pine_job` | N `horizon_wiki_deletion/<root>`, U | 0 |

Note: `lib/pine_client.rb` in OSS only defines `PineClient.enabled? => false`, so
these cannot be enqueued in OSS unless a private plugin overrides `PineClient`.

## 5. Legacy `lib/data_fixup/*` jobs outside `canvas_migrate::HANDLERS` (19 tags)

All 13 `CanvasOperations::DataFixup` subclasses and their `#run`,
`#process_range`, and `#delete_audit_attachment` tags are already registered via
`canvas_migrate::HANDLERS`. The remaining legacy `lib/data_fixup/*` enqueue
sites are:

| Site | Tag (receiver & method) | Key | CS |
|---|---|---|---|
| `lib/data_fixup/add_attachment_associations_to_all_assets.rb:111` | `DataFixup::AddAttachmentAssociationsToAllAssets.process_calendar_event_children_batch` | N `DataFixup::AddAttachmentAssociationsToAssets/<db>` | 0 |
| `lib/data_fixup/add_attachment_associations_to_all_assets.rb:151` | `DataFixup::AddAttachmentAssociationsToAllAssets.process_discussion_topic_children_batch` | N `DataFixup::AddAttachmentAssociationsToAssets/<db>` | 0 |
| `lib/data_fixup/add_media_data_attribute_to_iframes.rb:105` | `DataFixup::AddMediaDataAttributeToIframes.update_active_records` | N `DataFixup::AddMediaDataAttributeToIframes/<db>` | 0 |
| `lib/data_fixup/add_media_id_and_style_display_attributes_to_iframes.rb:109` | `DataFixup::AddMediaIdAndStyleDisplayAttributesToIframes.update_active_records` | N `DataFixup::AddMediaIdAndStyleDisplayAttributesToIframes/<db>` | 0 |
| `lib/data_fixup/clear_feature_flags.rb:23` | `DataFixup::ClearFeatureFlags.run` | N `DataFixup::ClearFeatureFlags:<flag>:<db>` | 0 |
| `lib/data_fixup/create_media_objects_for_media_attachments_lacking.rb:176` | `DataFixup::CreateMediaObjectsForMediaAttachmentsLacking.extract_attachment_ids_and_fix` | N `DataFixup::CreateMediaObjectsForMediaAttachmentsLacking/<db>` | 0 |
| `lib/data_fixup/create_media_objects_for_media_attachments_lacking.rb:186` | `DataFixup::CreateMediaObjectsForMediaAttachmentsLacking.main_fix_method` | N `DataFixup::CreateMediaObjectsForMediaAttachmentsLacking/<db>` | 0 |
| `lib/data_fixup/get_media_from_notorious_into_instfs.rb:76` | `DataFixup::GetMediaFromNotoriousIntoInstfs.fix_these` | N `DataFixup::GetMediaFromNotoriousIntoInstfs/<db>` | 0 |
| `lib/data_fixup/import_instfs_attachments.rb:121` | `DataFixup::ImportInstfsAttachments.run` | — | 0 |
| `lib/data_fixup/populate_root_account_id_on_models.rb:234` | `DataFixup::PopulateRootAccountIdOnModels.populate_root_account_ids` | N `root_account_id_backfill/<db>` | 0 |
| `lib/data_fixup/populate_root_account_id_on_models.rb:237` | `DataFixup::PopulateRootAccountIdOnModels.fill_with_zeros` | N `root_account_id_backfill/<db>` | 0 |
| `lib/data_fixup/populate_root_account_id_on_models.rb:240` | `DataFixup::PopulateRootAccountIdOnModels.fill_nonexistent_associations_with_zeros` | N `root_account_id_backfill/<db>` | 0 |
| `lib/data_fixup/populate_root_account_id_on_models.rb:249` | `DataFixup::PopulateRootAccountIdOnModels.populate_root_account_ids_override` | N `root_account_id_backfill/<db>` | 0 |
| `lib/data_fixup/populate_root_account_id_on_models.rb:261` | `DataFixup::PopulateRootAccountIdOnModels.populate_root_account_ids_override_table` | N `root_account_id_backfill/<db>` | 0 |
| `lib/data_fixup/populate_root_account_id_on_models.rb:585` | `DataFixup::PopulateRootAccountIdOnModels.run` | U `root_account_id_backfill_strand_<shard>` | 0 |
| `lib/data_fixup/recalculate_section_override_dates.rb:31` | `DataFixup::RecalculateSectionOverrideDates.run_for_shard` | N `RecalculateSectionOverrideDates.run_for_shard/<db>` | 0 |
| `lib/data_fixup/replace_media_object_links_for_media_attachment_links.rb:190` | `DataFixup::ReplaceMediaObjectLinksForMediaAttachmentLinks.update_active_records` | N `DataFixup::ReplaceMediaObjectLinksForMediaAttachmentLinks/<db>` | 0 |
| `lib/data_fixup/replace_media_object_links_for_media_attachment_links.rb:207` | `DataFixup::ReplaceMediaObjectLinksForMediaAttachmentLinks.update_dataset` | N `DataFixup::ReplaceMediaObjectLinksForMediaAttachmentLinks/<db>` | 0 |
| `lib/data_fixup/set_sizing_for_media_attachment_iframes.rb:80` | `DataFixup::SetSizingForMediaAttachmentIframes.update_active_records` | N `DataFixup::SetSizingForMediaAttachmentIframes/<db>` | 0 |
| `lib/data_fixup/set_sizing_for_media_attachment_iframes.rb:90` | `DataFixup::SetSizingForMediaAttachmentIframes.update_dataset` | N `DataFixup::SetSizingForMediaAttachmentIframes/<db>` | 0 |
| `lib/data_fixup/update_developer_key_scopes.rb:56` | `DataFixup::UpdateDeveloperKeyScopes.run_on_range` | N `DataFixup::UpdateDeveloperKeyScopes/<db>` | 0 |

## 6. Support helper fixers via `lib/support_helpers/controller_helpers.rb:31` (12 tags)

All invoked via `fixer.delay_if_production.monitor_and_fix` (no strand/singleton, CS 0):

- `SupportHelpers::AssetProcessorNoticeResubmission#monitor_and_fix`
- `SupportHelpers::AssetProcessorDiscussionNoticeResubmission#monitor_and_fix`
- `SupportHelpers::PlagiarismPlatform::ServiceAppender#monitor_and_fix`
- `SupportHelpers::AssignmentResubmission#monitor_and_fix`
- `SupportHelpers::SubmissionLifecycleManage::CourseFixer#monitor_and_fix`
- `SupportHelpers::Tii::MD5Fixer#monitor_and_fix`
- `SupportHelpers::Tii::Error2305Fixer#monitor_and_fix`
- `SupportHelpers::Tii::ShardFixer#monitor_and_fix`
- `SupportHelpers::Tii::AssignmentFixer#monitor_and_fix`
- `SupportHelpers::Tii::StuckInPendingFixer#monitor_and_fix`
- `SupportHelpers::Tii::ExpiredAccountFixer#monitor_and_fix`
- `SupportHelpers::Tii::LtiAttachmentFixer#monitor_and_fix`

## Sites explicitly left to other workers

- `jobs-grading` (184 tags in `/scratch/wave28/jobs-grading/tags`): modules,
  discussions, announcements, conferences, enrollment favorites/invitations,
  developer key multi-shard & token invalidation, LTI 1.3 content migration,
  accessibility scans/stats, error reports, timetable events, folder caches,
  `Attachment#touch`/`safe_delete_unused_instfs_uuid`/`submit_to_canvadocs`,
  `AccessToken#used!`, `EnrollmentTerm#touch_all_courses`, `JobsV2Controller.run_unstucker!`,
  `ContentZipper.process_attachment`, `Lti::NavigationCache#invalidate_cache_key`,
  `WikiPage#publish_if_scheduled`, `CoursePace#publish`, `GroupCategory#assign_unassigned_members`,
  `GroupAndMembershipImporter#import_groups_from_attachment`,
  `AuthenticationProvider::*#{soft_delete,restore_soft_deleted}_pseudonyms`,
  and all grading/quiz/outcome/rubric/Turnitin/submission jobs.
- `jobs-periodic`: `Alerts::DelayedAlertSender.{process,evaluate_courses}`,
  `BrandConfigReconciler.{process,process_account_async}`, `ExternalFeedAggregator.process`.
- `jobs-messaging` / `jobs-messaging-2`: `DelayedNotification.process`,
  `IncomingMailProcessor`, stream items, notifications, conversations, media.
- `jobs-courses` / `jobs-courses-2`: `ContentExport`, `ContentMigration`,
  `EpubExport`, `WebZipExport`, `MasterCourses::*`, `CoursesController` course jobs.
- `canvas_migrate::HANDLERS`: all 13 `CanvasOperations::DataFixup` subclasses +
  `Attachment#infer_encoding`, `Folder#clear_downstream_permissions`,
  `DeveloperKey#manage_external_tools_on_shard`, `ContextExternalTool#update_unified_tool_id`,
  `Lti::ToolConfiguration#update_unified_tool_id`, `BrandConfig#clear_dependent_caches`,
  `BrandConfig#save_and_sync_to_s3!`.
- Infrastructure (not job handlers): `config/initializers/delayed_job.rb`,
  `config/initializers/switchman.rb`, `app/models/progress.rb`.
