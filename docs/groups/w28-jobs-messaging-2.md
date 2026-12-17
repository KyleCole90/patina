# Messaging jobs pass 2 (slot 16)

- `93dd351b5f4` routes Ruby job claims and execution by `shard_id` across
  configured Switchman database servers and exposes `aws_sigv4::sign_get`.
- `ad298b0ae1e` claims `DelayedNotification.process`, `DelayedNotification#process`,
  `IncomingMailProcessor::IncomingMessageProcessor#process` and
  `IncomingMailProcessor::Instrumentation.process` (61 -> 65 messaging tags;
  `periodic: IncomingMailProcessor::Instrumentation#process` stays in `services.rs`).

## Gates (all local doubles, outbound blocked)

- **DelayedNotification (all 88 templates + bounce/missing fallback)**: Rails-vs-Rust
  diff passed identically (`88 messages`, `1 delayed_messages`, `10 stream_items`,
  `0 failed_jobs`; `163` jobs drained to local SMTP double, `13` future jobs queued).
- **Incoming mail + instrumentation**: Rails-vs-Rust diff passed against local
  IMAP/SMTP/StatsD double (`2 conv_msgs`, `1 disc_entries`, `2 sub_comments`,
  `2 bounces`, `1 error_reports`, `4 smtp`, `7 statsd`).
- **Two-server multi-shard delivery**: Rails-vs-Rust diff passed across
  `canvas_test_16` + `w28-postgres-16` (`canvas_remote_16`, shard `143`):
  `remote_msgs=3`, `conv_msgs=2`, `smtp=2` (`Reply-To` `143~<local>`), `0` login
  messages, `0` failed jobs, cross-shard IMAP reply landed on remote shard.
- **Negative control**: mutating `New Announcement` subject in `tpl_discussions.rs`
  failed both DB (`remote.messages`) and SMTP diffs; reverted and verified clean.
- **Messaging spec sample (Rails worker stopped)**: `117` conversation, `35` stream
  item and `2` single-shard media API examples passed (`199` requests `served="rust"`,
  `0` proxied); the 4 remaining examples fail identically in external Rails mode.
- **Unit/DB tests & static checks**: `13/13` `job_handlers::messaging` tests pass;
  `write-safety/check.py --direct` = `0`; `Fallback(` = `0`; direct proxy calls = `0`.
