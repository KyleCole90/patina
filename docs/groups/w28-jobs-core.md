# Wave 28 jobs core

## Deployment status

Keep Rails workers available for unregistered jobs. The native worker handles the
default database. It does not yet replace every deployment of inst-jobs. No HTTP
controllers changed. The edited code added no fallback or direct forwarding sites
(0 to 0 for both). There is no new HTTP traffic measurement.

## Implementation

- 03e904fa589 added the tag registry shared by domain workers.
- 9064bb853fe added Psych job decoding, PerformableMethod and ActiveJob wrapper
  parsing, and web registration at server boot. The decoder preserves Ruby values
  for the registered methods. It does not instantiate Ruby classes or implement
  every ActiveJob serializer.
- f94e4a07396 selects supported tags before claiming a row, honors default shard
  holds and blocked strands, renews owned locks, and runs serial batches and
  progress callbacks. Existing queue ordering, strand and singleton triggers,
  retry and failure storage also serve the registered jobs. Periodic audit uses
  an advisory lock and singleton rows. The worker reschedules in the failure
  path too. Includes 48 fan-outs and eight retention handlers.
- 81d639100f3 added the standalone worker, database-backed signing key rotation,
  and mail and live event ticks for unconfigured services.
- d7255eb4ece applies standard database timezone offsets to local callbacks
  before jitter. e656ca09f2b handles assignment timeouts and feature cleanup.
- 75c39ccdee4 and 72103700b04 connect the 44 migration tags from 349e18cde31
  to the web and standalone workers. The migration worker tested its callbacks
  separately. The integrated registration passed the web compile check and
  commit guard. A source scan found no duplicate migration tags.

## Running

From the Rust workspace build with
`cargo build --profile gate --target x86_64-unknown-linux-musl -p canvas-server --bin canvas-jobs`.
Use the same configuration as the server, including DATABASE_URL, ENCRYPTION_KEY,
CANVAS_UPSTREAM and CANVAS_ROOT. Run from the Rails root or set CANVAS_ROOT
explicitly so configuration and plugin feature directories resolve correctly.

- `canvas-jobs audit` fills in missing periodic singleton rows.
- `canvas-jobs drain` runs supported due jobs until the queues have no more work
  eligible for this worker. It does not seed the schedule.
- `canvas-jobs run` polls in the foreground.
- `canvas-jobs --pid DIR start` launches a daemon using a locked PID file and
  a Unix socket. Use the same directory with `status`, `restart`, and `stop`.
  The default is tmp/pids.

## Verification

- On slot 13 the Rails initializer registered 56 active schedule names. Compared
  96 fan-out rows across two runs of the 48 callbacks with Rails, normalizing
  generated IDs and checking jitter ranges. No differences. The CLI audit twice
  produced 56 unique singletons. After forcing all due, the isolated CLI ran
  65 jobs, rescheduled all 56 once and produced no additional failed rows.
- Exercised progress, serial batches, held and blocked work, nine JWK settings,
  duplicate daemon start, status, restart and stop. Compared retention cutoffs
  and referenced runners with Rails. The assignment fixture covered 48 rows
  including STI and exact cutoffs. Rails updated eight and preserved 40.
  Two of three feature flags survived in the matching cleanup fixture.
- The initializer specs had 15 examples, zero failures and six pending plugin
  sharding examples. Changing the error-report cron offset from 2 to 3 failed
  the next-run assertion (13:33 versus 13:32). Restored the original and
  compared the file bytes. Used a job-specific mutation and database fixtures
  in place of the HTTP gate script and two-mode controller specs.
- The jobs library passed 43 tests. Two domain replay tests require separate
  databases and were ignored. Both the jobs and web crates passed gate checks.
  The standalone binary test predates the timezone, cleanup and migration
  additions.
- Write safety reported zero fallbacks after writes.

## Remaining work

The CLI run initially left 40 downstream tags in the queue. Domain callbacks
land independently. At 72103700b04, 27 of these tags still had
no exact string match in the jobs and web registries. This source scan does
not measure the number of jobs Rails ran. The full downstream chain still
needs a combined replay after all domain registrations land.

Configured IMAP, SQS, Kinesis, Consul rotation, optional federation and HaStore
jobs, cron overrides, cross-region and remote shard execution still need
integration. The worker does not evaluate database.yml ERB. Set
CANVAS_DATABASE_SERVER_ID and CANVAS_DATABASE_TIMEZONE explicitly where needed.
The single daemon does not cover all inst-jobs worker pools and control flags.
Configured Sentry diagnostics for duplicate assignment failures were not ported.

### Downstream tags without a match at 72103700b04

- `AccessToken.send_expiration_reminders`
- `Alerts::DelayedAlertSender.process`
- `AssetUserAccessLog.compact`
- `Assignment.disable_post_to_sis_if_grading_period_closed`
- `Attachments::GarbageCollector::ContentExportAndMigrationContextType.delete_content`
- `Attachments::GarbageCollector::ContentExportContextType.delete_content`
- `Auditors::ActiveRecord::Partitioner.process`
- `Auditors::ActiveRecord::Partitioner.prune`
- `AuthenticationProvider::LDAP.ensure_tls_cert_validity`
- `AuthenticationProvider::OpenIDConnect::DiscoveryRefresher.refresh_providers`
- `AuthenticationProvider::OpenIDConnect::JwksRefresher.refresh_providers`
- `AuthenticationProvider::SAML::MetadataRefresher.refresh_providers`
- `BrandConfigReconciler.process`
- `Course.sync_with_homeroom`
- `EnrollmentState.recalculate_expired_states`
- `ExternalFeedAggregator.process`
- `MissingPolicyApplicator.apply_missing_deductions`
- `ObserverAlert.create_assignment_missing_alerts`
- `Purgatory.expire_old_purgatories`
- `Quizzes::QuizSubmissionEventPartitioner.process`
- `Quizzes::QuizSubmissionEventPartitioner.prune`
- `Reporting::CountsReport.process_shard`
- `ScheduledPost.process_scheduled_posts`
- `ScheduledSmartAlert.queue_current_jobs`
- `SimplyVersioned::Partitioner.process`
- `StreamItem.destroy_stream_items_using_setting`
- `YoutubeMigrationService.process_stuck_scans`
