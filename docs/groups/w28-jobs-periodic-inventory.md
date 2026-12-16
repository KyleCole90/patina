# Periodic downstream inventory at 71c69778e4a

These 27 tags from the jobs-core replay had no exact registry match.
The check suite does not run the cron scheduler, so these sites generate
zero scheduled callbacks there. Each produced one row in the frozen
July 4 jobs-core fixture. Lines refer to config/initializers/periodic_jobs.rb.
Line 95 requests a regional singleton named `periodic:region: TAG`.
Lines 57–68 skip queued duplicates per shard and enqueue priority 40
on strand `TAG:database_server_id`. Scheduled posts overlap grading.

| Line | Downstream method | Cron |
|---|---|---|
| 172 | `AccessToken.send_expiration_reminders` | `0 6 * * *` |
| 163 | `Alerts::DelayedAlertSender.process` | `30 5 * * *` |
| 378 | `AssetUserAccessLog.compact` | `42 * * * *` |
| 362 | `Assignment.disable_post_to_sis_if_grading_period_closed` | `*/5 * * * *` |
| 176 | `Attachments::GarbageCollector::ContentExportAndMigrationContextType.delete_content` | `37 1 * * *` |
| 180 | `Attachments::GarbageCollector::ContentExportContextType.delete_content` | `37 3 * * *` |
| 221 | `Auditors::ActiveRecord::Partitioner.process` | `0 0 * * *` |
| 227 | `Auditors::ActiveRecord::Partitioner.prune` | `0 0 * * 6` |
| 286 | `AuthenticationProvider::LDAP.ensure_tls_cert_validity` | `30 0 * * *` |
| 278 | `AuthenticationProvider::OpenIDConnect::DiscoveryRefresher.refresh_providers` | `15 1 * * *` |
| 282 | `AuthenticationProvider::OpenIDConnect::JwksRefresher.refresh_providers` | `25 1,13 * * *` |
| 262 | `AuthenticationProvider::SAML::MetadataRefresher.refresh_providers` | `15 0 * * *` |
| 358 | `BrandConfigReconciler.process` | `0 3 * * 6` |
| 370 | `Course.sync_with_homeroom` | `5 0 * * *` |
| 302 | `EnrollmentState.recalculate_expired_states` | `*/5 * * * *` |
| 115 | `ExternalFeedAggregator.process` | `*/30 * * * *` |
| 306 | `MissingPolicyApplicator.apply_missing_deductions` | `*/5 * * * *` |
| 334 | `ObserverAlert.create_assignment_missing_alerts` | `*/15 * * * *` |
| 350 | `Purgatory.expire_old_purgatories` | `0 0 * * *` |
| 233 | `Quizzes::QuizSubmissionEventPartitioner.process` | `0 0 * * *` |
| 239 | `Quizzes::QuizSubmissionEventPartitioner.prune` | `0 0 * * 6` |
| 123 | `Reporting::CountsReport.process_shard` | `0 11 * * 0` |
| 402 | `ScheduledPost.process_scheduled_posts` | `*/30 * * * *` |
| 366 | `ScheduledSmartAlert.queue_current_jobs` | `5 * * * *` |
| 257 | `SimplyVersioned::Partitioner.process` | `0 0 * * *` |
| 131 | `StreamItem.destroy_stream_items_using_setting` | `45 */6 * * *` |
| 205 | `YoutubeMigrationService.process_stuck_scans` | `*/30 * * * *` |
