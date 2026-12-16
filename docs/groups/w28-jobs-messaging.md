# Messaging and media jobs

- afe73f928db inventories producers, scheduling and sampled enqueue counts.
- d447718d9aa ports unread counts, scrubbers, consolidation and partition upkeep.
- 1e445c32775 queues attachment and group notifications.
- 78566e290e9 registers 50 web tags for inbox, streams, announcements,
  media, caption retries, mailbox scheduling, bounces and channel actions.
- d41b537471c renders daily and weekly digests, dispatches staged messages
  and schedules individual retries for failed batch members.
- a16cbb59560 restores the missing codec job for a new inbox media object.

Slot 16 Rails and Rust both passed 117 conversation, 35 stream item and
two media API examples. All 197 logged requests ran in Rust. The traces matched
by tag, including 11 batch updates, four deliveries and eight codec jobs.
Compared fixture rows, stream data, notification bodies and job YAML.
The 12-test message gate included a local database comparison. All 11
permanent tests passed after reverting the digest priority mutation.
Unread visibility and mark-as-read mutations also failed as expected.
Write safety found zero violations. `Fallback(` stayed at zero.
The new handlers contain no direct proxy calls.

Remaining work includes DelayedNotification.process across polymorphic
assets and templates. The registry selects by tag and cannot safely
claim just the supported templates. Configured incoming mailbox reads,
reply processing and unread instrumentation need mail transports.
Production Redis, SMTP, SNS, Slack and Kaltura were not exercised live.
Used test delivery, local SQS responses and direct CSV import after
the private-address check. Multi-shard delivery remains unverified.
