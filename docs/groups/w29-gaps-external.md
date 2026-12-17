# w29 gaps-external (slot 12)

The worker started on Gemini neon and finished on Opus medium.
All Rails and Rust runs used the `--internal` Docker networks
`w29-ext-12` and `w29-fakes-net-12`. The Rails side ran against
loopback fakes from `/scratch/wave29/gaps-external/fakes.py`.
Nothing was sent to an external host.

## Landed

| SHA | What | Gate |
|-----|------|------|
| `4a8c3d8a302` | InstAccess remote-shard masquerade, SAML UK Federation and InCommon MDQ (Redis group cache, generated metadata, Rails error copy), Ritex `\define` macros and array options, K-5 `progress_pill`, localized grades, quiz and settings copy, English error pages | `http_probe.py` 42 cases: 0 diffs, 0 proxied. A mutant in `inst_access.rs` fails the probe. a11y 29/29, `table_tests`, `every_tag_has_one_owner`, write-safety 0 |
| `8376c531267` | `NotificationFailureProcessor` routes a notice for another shard's message to that shard's pool instead of failing the job. The SQS pollers delete with `DeleteMessageBatch`, like `Aws::SQS::QueuePoller` | `jobs/job_probe.py`: failure and bounce notices on two shards, 0 diffs. The pre-fix binary shows 5 diffs on the same probe |

## Before and after

- Batch 1 HTTP probe: the baseline had diffs in all 5 areas
  (`baseline_http_probe.txt`). It now has 0 diffs.
- Notification failures: Rails updated the remote-shard
  messages and Rust failed the job. Rust now matches Rails.
- Bounce notices (permanent, transient, suppressed, debounced,
  non-bounce): these already matched and were confirmed.

## Harness fixes worth knowing

- `http_probe.py` now re-signs its InstAccess JWTs on every run.
  The seeded tokens had expired, so all 8 InstAccess cases got
  401 on both sides and passed while checking nothing.
- The SQS fake now implements `DeleteMessageBatch`.
- `job_probe.py` runs Rails with a copied `config/`, because the
  repo mount is read-only. It runs Rust through
  `/rust_test/run_jobs`.

## Left, with reasons

Claude weekly usage was at 91% when I stopped. The
`incoming/mailbox.rs` batch delete uses the same `sqs_call` as
the verified failures path, but no incoming-mail end-to-end
probe has run.

These paths still need a Rails-vs-Rust probe. The fakes
already serve their endpoints, and each item needs its own
seed and harness:

- S3: `BrandConfig#save_and_sync_to_s3!`, and the S3 side of
  `ContentExportContextType.delete_content`.
- InstFS: `delete_content`, `Purgatory.expire_old_purgatories`,
  and `safe_delete_unused_instfs_uuid`.
- IMAP and SQS incoming mail: `IncomingMessageProcessor#process`.
- Kinesis: `Canvas::LiveEvents#heartbeat`.
- HaStore and MultiCache: `validate_consul_event` (Consul, Redis,
  StatsD).
- Cross-region periodic fan-out (`send_in_each_region`,
  `with_each_shard_by_database_in_region`). Coordinate with
  jobs-daemon first.
- Remote-shard `BrandConfig` parent chains, in `periodic/brand.rs`
  and `migrate/src/brand.rs`.
- UK Federation `refresh_providers` across all shards in the
  region.
- Localized alert templates (`periodic/alerts.rs`).

One possible config gap remains. Rails gets SQS credentials for
notification failures from `notification_failures_creds` in
Rails credentials or Vault. Rust reads only the yml keys, Vault,
or the environment. The probe set both sources, so it did not
test this.

Spec patches: none.
