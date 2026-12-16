# SIS, account and identity jobs

Source at `436e786701f`. The HTTP traffic TSVs do not count queue rows.
A temporary AFTER INSERT trigger on slot 15 counted these jobs across the
309 Rails check-suite examples in users_api, people/users, terms_of_use and
authorization/oauth (one Selenium timeout). User#update_root_account_ids
1092, Account.invalidate_inherited_caches 12, Enrollment.recompute_due_dates_and_scores
11, Attachment.migrate_attachments 7, other listed tags had no inserts in that subset.
P denotes production-only delays (zero queued by default in test).
Whole-suite frequencies remain unknown.
S means singleton, N means n_strand, T means strand, and a dash means
no serialization option. IDs in keys denote the corresponding global ID
unless the key uses a birth-shard ID. Lines on the same row share a body.

| Source | Method | Scheduling |
|---|---|---|
| app/models/sis_batch.rb:182 | SisBatch.process_all_for_account | S sis_batch:account:birth_id |
| app/models/sis_batch.rb:196 | Account#update_account_associations on failure | S account:update_account_associations:birth_id |
| app/models/sis_batch.rb:423 | SisBatch#do_batch_end_work | - |
| app/models/sis_batch.rb:438 | SisBatch#write_errors_to_file | P - |
| app/models/sis_batch.rb:933 | Enrollment::BatchStateUpdater.run_call_backs_for | N restore_states_batch_updater/account |
| app/models/sis_batch.rb:953 | Progress for SisBatch#restore_states_for_batch | N restore_states_for_batch/account |
| lib/sis/csv/import_refactored.rb:271,374 | run_parallel_importer | T sis_account_import:root or N sis_parallel_import/strand_account (271 P) |
| lib/sis/change_sis_id_importer.rb:104 | ensure_global_lookup_record | P - |
| lib/sis/enrollment_importer.rb:79 | Enrollment.batch_add_to_favorites | T batch_add_to_favorites_root |
| app/models/account.rb:766 | Account#update_account_associations | P - |
| app/models/account.rb:803,813 | Account#clear_downstream_caches | S Account#clear_downstream_caches/id/keys (803 P) |
| app/models/role_override.rb:43 | Account#clear_downstream_caches | P S clear_downstream_role_caches:account |
| app/models/account.rb:1028 | Account.invalidate_inherited_caches | S Account.invalidate_inherited_caches_id |
| app/models/csp/account_helper.rb:178 | Account.invalidate_inherited_caches | P - |
| app/models/account.rb:2759,2766 | update_user_dashboards, clear_k5_cache | - |
| app/controllers/grading_schemes_json_controller.rb:100 | recompute_assignments_using_account_default | P T recompute_account_default/account |
| app/models/account.rb:2999 | regrade_affected_assignments | P T recalc_account_default/server and S recalc_account_default:course |
| app/models/account_notification.rb:66,357 | create_alert, broadcast_messages | S create_notification_alert:id, account_notification_broadcast_messages:id |
| app/models/account_report.rb:131 | run_report | N account_reports/root |
| app/models/account_report.rb:190 | delete_account_report_rows | - |
| gems/plugins/account_reports/lib/account_reports/report_helper.rb:389 | run_account_report_runner | N account_report_runner/root |
| app/models/user.rb:720 | User#update_root_account_ids | - |
| app/models/user.rb:724 (also via app/models/pseudonym.rb:236) | User#update_account_associations | P - |
| app/models/course.rb:1599,1981 and app/models/course_section.rb:310 | User.update_account_associations | P - |
| lib/user_merge.rb:218 and app/models/split_users.rb:541,542 | Enrollment.recompute_due_dates_and_scores | - |
| lib/user_merge.rb:220 | Attachment.migrate_attachments | - |
| app/models/microsoft_sync/group.rb:125,138 | run_later (full, partial) | S MicrosoftSync::Group:id:enqueue_future_sync or enqueue_future_partial_sync |
| lib/microsoft_sync/state_machine_job.rb:254,335 | run | T job_class:record_class:id |
| app/models/microsoft_sync/user_mapping.rb:160 | delete_user_mappings_for_account | P S microsoft_sync_delete_old_user_mappings_account_id |
| app/models/communication_channel.rb:611,617 | MicrosoftSync::UserMapping.flag_as_needs_updating_if_using_email | P - |
| app/controllers/accounts_controller.rb:1200,1202 | provision_horizon_tenants, delete_horizon_tenants | S method:root_uuid |
| app/controllers/accounts_controller.rb:1897,1935 | Progress for Account::BulkUpdate#remove_users, update_users | - |
| app/controllers/users_controller.rb:2466 | AccessToken.invalidate_mobile_tokens! | P - |
| app/models/institutional_tag.rb:67 | InstitutionalTag#cascade_archive_associations | P S InstitutionalTag#cascade_archive_associations_id, low |
| app/models/institutional_tag_category.rb:55 | InstitutionalTagCategory#cascade_archive_tags | P S InstitutionalTagCategory#cascade_archive_tags_id, low |
| config/initializers/periodic_jobs.rb:126 | Account.update_all_update_account_associations | Sunday 10:00, per database |
| config/initializers/periodic_jobs.rb:309 | ConcludedGradingStandardSetter.preserve_grading_standard_inheritance | every 5 minutes, low, per database |
| config/initializers/periodic_jobs.rb:289,293,297 | SisBatchError.cleanup_old_errors, AccountReport.delete_old_rows_and_runners, SisBatchRollBackData.cleanup_expired_data | every 15 minutes, low, per database, handled by jobs maintenance |
