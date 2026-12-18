# w30 gaps-external (slot 12)

Opus medium. Area: the cp29 part-3 rows "jobs-files", "incoming
mail" and "media". Every Rails and Rust run used the `--internal`
Docker network `w30-ext-12` (198.51.100.0/24) with loopback fakes
from `/scratch/wave30/gaps-external/fakes.py` (S3, SQS, InstFS,
IMAP, Kaltura). An outbound probe from that network was blocked.
Nothing was sent to an external host.

## Landed

| SHA | What | Gate |
|-----|------|------|
| `3ceb4885e61` | InstFS deletes (Purgatory.expire_old_purgatories, safe_delete_unused_instfs_uuid, audit expiry) send the request. The old code used redirect limit 0 and sent nothing. safe_delete no longer fails on a NULL root_account_id. InstFS upload and read get the CanvasHttp loopback check | purgatory, purgatory_loopback: 0 diffs |
| `1babb4c38f0` | SQS incoming mail polls like `Aws::SQS::QueuePoller` (one message, wait 20, idle stop, raw mail from S3). IMAP fetches and deletes one message at a time. `incoming_mail_creds` and `notification_failures_creds` come from Vault or Rails credentials (`Canvas::AwsCredentialProvider`), not YAML keys. A bounce queues its DeliverWorker, a failed email records "Message delivery failed", and the processor reports errors with their cause | mail_imap, mail_sqs, failures, failures_nocreds: 0 diffs |
| `da5630af0be` | BrandConfig `save_and_sync_to_s3!` reads `canvas_cdn_creds`, then `canvas_cdn.yml`, then the AWS env. It builds the aws-sdk URL, including `AWS_ENDPOINT_URL_S3` | brand: 0 diffs |
| `45d00b44810` | Kaltura media download reuses the `clone_url` port (`:rename`, no quota). Content type follows `uploaded_data=`: a known preflight type, else a `file` sniff, else the preflight or HTTP type | kaltura: 0 diffs |
| `6078514d40f` | `ContentExportContextType.delete_content` follows `make_childless`: `exists?` HEADs, children of a missing export deleted (with the content tag sync), every kept child re-rooted, and deleted or broken marked once per batch | gc_s3, gc_s3_missing, gc_instfs: 0 diffs |

## Before and after

`probe.py`, all 11 cases, same seeds and fakes:

| Case | cp29 binary | Final |
|------|-------------|-------|
| brand | 6 | 0 |
| failures | 1 | 0 |
| failures_nocreds | 4 | 0 |
| mail_imap | 3 | 0 |
| mail_sqs | 7 | 0 |
| gc_s3 | 4 | 0 |
| gc_s3_missing | 4 | 0 |
| gc_instfs | 3 | 0 |
| kaltura | 2 | 0 |
| purgatory | 3 | 0 |
| purgatory_loopback | 1 | 0 |
| Total | 38 | 0 |

Each case compares DB rows (attachments, messages, conversation
messages, progress, content tags), jobs, failed jobs, error
reports, and fake state: S3 objects and requests (method, key,
copy source, access key, ACL, cache control), HEADs, SQS
requests and messages left, IMAP commands and folders, InstFS
files and requests, and Kaltura requests.

Write-safety: no new flags. One fewer (media download).

## Harness notes

- Rust reads `CANVAS_REDIS_HOST` (default `redis`), not
  `REDIS_URL`. On an internal network each failed lookup costs
  5s in every `protect()` call, which looked like a Kaltura hang.
- The S3 and InstFS request lists of the gc cases are compared
  as multisets. Rails runs `Parallel.each(in_threads: 10)`, so
  the order across attachments is not defined.
- Attachment filenames get a `{time}_{rand}__` prefix. The query
  normalizes it.
- Rails needs `public/dist` (the `canvas-lms_public_dist`
  volume) for `BrandableCSS.default_variables_md5`.
- The mail seed needs a `notification_id`, or the handler
  returns before it replies.

## Left, with reasons

- One gc_s3_missing Rails run raised `undefined method
  'table_name' for nil` in Switchman's `models_for_table`
  inside a Parallel thread and marked the root broken. The
  next run did not raise. This is a Rails thread race, not
  behavior to port.
- The mail DeliverWorker retry ErrorReport depends on
  jobs-framework's 2744babd536. The gate matched once this work
  was rebased onto it.
- The GC error capture (`attachment_garbage_collector`) writes
  category and message like Rails, but its data hash is
  approximate. No case triggers it.
- Real AWS, InstFS and Kaltura services were not used (out of
  scope).
- Unit tests: canvas-web, canvas-web-core and canvas-migrate
  pass, except 3 messaging tests that need
  `CANVAS_RUST_TEST_DATABASE_URL` and web-core
  `user_content::message::tests::profile_links`. That file is
  not part of this work.
