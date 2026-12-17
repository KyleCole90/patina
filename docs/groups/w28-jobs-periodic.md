# Periodic worker results

The [inventory](w28-jobs-periodic-inventory.md) records the 27 callbacks
without a registry match at the jobs-core baseline. This group implemented
25 of them. Messaging supplied the StreamItem callback (78566e290e9).
Grading owns ScheduledPost and its two follow-up tags. At e5ac07ddcbc
the shared registry still lacked that callback. The other 39 of the
40 jobs-core downstream strings had a registry match.

The integrated replay left **zero jobs for Rails** and zero failed jobs.
The Rust worker ran 97 jobs, then 10 more after advancing the remaining
jittered callbacks. All 56 future periodic schedules remained. A seeded
scheduled comment was posted and its later grade was left alone. The
private replay database had no Rails worker.

This result includes the grading worker's tested but pending scheduled.rs
(blob 4ddfbbbd4e7342292d20424d555d7d349f493eb8) and its three registry
entries, applied only to the integration build on c1ef0462ff0 with the
mailbox changes from e5ac07ddcbc. See suite19.log, integration.patch and
scheduled-integration.rs. The previous replay without that integration
ran 95 plus 10 jobs and left one ScheduledPost.process_scheduled_posts
row (round17-results/combined.log). Production rollout depends on the
grading worker's landing. The replay forced all 56 audit rows due, then
advanced pending downstream jobs once, on a March 15 UTC fixture.

## Landings

| Commit | Change |
| --- | --- |
| 57b59edd207, 068e829834f | Call sites, schedules, strand and singleton inventory |
| 37db10a1270 | Five-field cron overrides and database timezone environment lookups |
| f9715f8e752 | Audit, quiz and version partitions, alerts, counts, closed periods |
| 2e14e74eeeb, 1cd2f18a888 | Resumable access-log compaction and per-root bookmarks |
| 6ac4d7a4436 | Provider refresh, token reminders, file expiry, course and enrollment updates, missing grades, key rotation, live events and scan recovery |
| 77a84b88868 | Alert delivery, feed announcements and brand reconciliation |
| 97a713d929f | Configurable daemon pools, queue filters, priority bounds and periodic audit control |
| d4251ee41b2 | IMAP and SQS depth, StatsD gauges and duplicate assignment diagnostics |
| 97c81ad6b3f | HaStore probe and signed UK federation refresh |
| e5ac07ddcbc | Share ad298b0ae1e mailbox clients and StatsD between scheduled and direct instrumentation |

Across 43 touched source files, both literal `Fallback(` and direct
proxy call counts were 0 before and 0 after (counts.py).
The write-safety check ran before each request. The changes add no HTTP
routes. The check suite does not invoke the cron scheduler, so the
comparisons used the actual worker, Rails job payloads and database copies.

## Reproduction and evidence

The test programs and logs are in /scratch/wave28/jobs-periodic. The
temporary periodic-probe harness boots the server's application and calls
the worker with a fixed clock. Most web comparisons used 2027-03-15
12:00 UTC. Rails ran on the private Rails copy of slot 13 through
rails runner with Timecop. Rust ran on a separate copy. Real outbound
delivery was disabled. The tests used local HTTP, TLS, IMAP, Redis,
SQS, StatsD, S3, Consul and Kinesis doubles. Generated identities and
timestamps were normalized where independent seeds or allocation order
differed, retaining foreign-key relationships.

* The comparison log records nine native callback comparisons with zero
  differences. They include create/prune boundaries, version partition
  indexes and triggers, smart and observer alert eligibility, snapshots,
  closed grading periods and follow-up queue entries. Skipped runs
  supplied negative controls. The cron oracle exercised 12 expressions.
* auagate.py and ripgate.py compared sparse access-log batches, previous
  and current day processing, truncation, bookmarks, resume and repeat
  runs. rerunweb compared enrollment states, homeroom dates and course
  defaults, users and purgatories at the expiry boundary.
* missinggate.py compared six submission cases, scores, grade audit,
  participation and queue state. gcgate.py and s3gate.py covered 15
  attachments, shared owners, both context filters and signed object
  copy/delete requests. tokengate.py checked messages, policies,
  confirmation codes and dispatch. In this OSS copy Rails raised on
  Account#primary_domain. The reference supplied nil for that missing
  method to exercise the fallback profile link (oss-token.log).
* authgate.py and ldapgate.py compared OpenID discovery, JWKS, SAML,
  skipped providers, verified and rejected TLS and connection failure.
  livegate.py checked three decoded records and seven progress rows.
  consulgates.py compared three atomic rotations, previous keys and an
  immediate second pass. The fixture supplied the job tag to the Rails
  live-event context.
* domain.py compared alert messages, daily summaries, notification
  policies and dispatch. A second run suppressed repeats. Seven feeds
  exercised RSS and Atom, two announcements, author participation,
  materialized views, failed downloads and skipped contexts. brandgate.py
  checked the default-shard no-op and a direct account callback with
  stale and unchanged children, generated assets and a second pass.
  The Rails brand oracle recorded saves locally. The Rust callback uses
  the asset writer from e537ad23076.
* poolgate.py exercised start, status, restart, stop and drain with three
  configured workers on two queues. Four eligible jobs ran. Two priority
  exclusions, one unknown tag and one unselected queue remained.
  No periodic jobs appeared with the auditor disabled. The parser unit
  test rejected invalid ranges and negative worker counts.
* diagtest.py checked an enabled and a disabled duplicate-report flag,
  the grouped account count and unchanged timeout boundary. It compared
  three mailbox gauges, both signed SQS requests and periodic rescheduling.
  optional.py tested signature rejection, signed metadata, a missing
  entity, a deleted provider and idempotence. HaStore tested a 30-second
  key, a Consul event for the selected datacenter, the real 15-second
  wait and both gauge values. Each optional schedule took the audit
  count from 56 to 57 in isolation.

The remote gate used the worker routing from 93dd351b5f4 and a named
schema in another database. Without the configured server, while jobs
were held, and while singleton work was blocked, the job stayed queued.
When released, timeout rows matched the Rails reference. Both public
schema sentinels stayed unchanged (remote.out).

The final suite reran on the integrated worker. Two fixture resets were
needed. Earlier negative runs had left failed jobs, so the Consul check
now compares counts before and after. The missing-grade seed also resets
two submission fields changed by the alert case. Both passed on rerun
(consul17.out and missing17.out). The shared mailbox revision passed
diag-18.out and ha-18.out. The feed mutation changed a successful refresh
from 120 minutes to 119. The comparison caught the changed refresh_at
fields (clean19.out and mutated.out), then the mutation was reverted.

## Limits

* The combined replay measures the seeded current region. Cross-region
  fan-out, multi-datacenter deployments, cross-shard brand ancestry and
  all domain callbacks operating on remote schemas remain unverified.
  Brand repair leaves a remote parent reference intact.
* Worker groups are asynchronous tasks in one daemon. Process recycling,
  memory limits, parent-process work distribution, Consul health checks
  and forced interruption flags remain outside this implementation.
  Cron accepts five fields and common aliases. Arbitrary Ruby ERB,
  seconds and all Fugit timezone variants are unsupported. Database
  timezone expansion supports literal values, ENV lookup and ENV.fetch.
* Configured mailbox coverage here measures unread depth. Message
  ingestion, bounce and failure processing belong to messaging. HaStore
  probes one Redis URL and does not implement the external invalidation
  listener. The federation job uses the existing signature validator,
  refreshes local providers and skips the Redis group-XML cache.
* Feed parsing covers the tested RSS and Atom shapes. Alert delivery
  uses English templates and a separate repetition key. The sparse
  homeroom and missing-grade fixtures do not cover every course setting
  or opt-in live-event variant. The Kinesis gate covers direct records,
  not the full buffered producer, all credential providers or metrics.
  Sentry coverage is the account-count message, without full SDK scope
  or sampling behavior. No test contacted a production service.
