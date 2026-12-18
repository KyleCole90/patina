# Wave 31: jobs-gates (slot 16)

Brief: give a Rails-vs-Rust gate to every job type in the Rust registry
that w27-w30 did not gate. Also, from w30-jobs-framework: add a
`Delayed::RetriableError` equivalent, gate the EmailWorker error-class
change, and stop the w29 copyworker gate from skipping BackgroundJob
ErrorReport rows. From w30-gaps-external: gate the export GC
error-report data hash.

## Result

| Item | Before | After |
|---|---|---|
| Registry tags with a Rails-vs-Rust gate | 428 of 483 (w27 37, w28-w30 391), 11 with none | 478 of 483; the other 5 have only a w28 fixture gate (listed below) |
| w31 jobs gate (`rust/scripts/w31-jobs-gates`) | - | 0 of 8 PASS on the first build, then 9 of 9 PASS |
| w29 copyworker gate | 13 of 13, BackgroundJob rows skipped, other reports' data not compared | 13 of 13 PASS; BackgroundJob rows compared, Rails runs the production worker loop |
| `Delayed::RetriableError` | none | `JobError::retriable`: no BackgroundJob report, cause chained into `Progress::Work`'s report |
| EmailWorker error class | not gated | gated (copyworker `submit_failure_no_email`, 3 reports) |
| Export GC error-report data | not gated | gated (`gc_instfs_dup`): the InstFS duplicate fallback downloads, and the message and data match |
| Mutation control (G4) | - | A mutant build with 4 mutations: the w31 gate drops to 5 of 9 and copyworker to 4 of 13 (each mutant caught, table below) |

The tag list with the evidence for each tag is in
`rust/docs/groups/w31-jobs-gates-tags.tsv`. `tags.py` in the gate
directory builds it from `TAG` consts and `HANDLERS` in
`crates/jobs/src/registry`, the web job handlers, migrate and services.
A tag counts as gated when a w27-w30 report or gate harness names it
and that gate compares Rails with Rust.

## Commits

| SHA | What |
|---|---|
| `36137fc8329` | `JobError::retriable` and `caused_by`. The worker's `CURRENT_JOB` and `PERFORM_CONTEXT` task-locals and `error_report::with_job_context`. `capture` merges them, and `capture_in_thread` is used for GC. Ruby CSV errors. The GC InstFS duplicate fallback (`purge::duplicate_file`, `access_url`, `garbage::instfs_download`). Clone report message and body. |
| `449bc5e090e` | Course, mail and stream fixes: preferences, re_send state, from_name, Reply-To id, SMTP CRLF, conversation stream upsert order, topic `Loaded` timestamps, Kaltura sessions. |
| `cf4bea67ef1` | `rust/scripts/w31-jobs-gates` (gate, fakes, 9 cases, `tags.py`). The w29 copyworker gate takes `SLOT`, runs the production worker loop and compares every BackgroundJob report. |

## Mutation control (G4)

One mutant build of the final source, with the source restored
afterwards (the `git diff` then matched the pre-mutant diff line for
line):

| Mutant | Caught by |
|---|---|
| M1: `job_failed` writes the report for a retriable error | gradebook_bad_csv: 2 error_reports instead of 1, and the progress message names the wrong report id |
| M2: `with_job_context` adds nothing | captions (error report data), and copyworker over_quota, 404, redirects, malformed, relative, ssrf, submit_failure, submit_failure_no_email |
| M3: Reply-To uses the local message id | courses (mail Reply-To) |
| M4: GC message "Expected 200 got" | gc_instfs_dup (error_reports message and data) |

The clean build (b5) passes 9 of 9 and 13 of 13.

## Gate

`rust/scripts/w31-jobs-gates` runs on slot 16. `infra.sh` creates the
`--internal` network `w31-jobs-gates-net` (198.18.246.0/24) with its own
Postgres (`canvas_test_16`, schema from the dev database), Redis
(32 dbs), the gaps-external fakes (S3, InstFS, SQS, IMAP and Kaltura,
with captionAsset and media.update added) and an SMTP fake. A
`curl 1.1.1.1` from the network fails.

`world.rb` seeds one course world once. For each case, `cases/<case>.rb`
enqueues the jobs with Rails at the frozen time 2026-06-15T12:00Z, and
the gate snapshots the database. Rails then runs the jobs twice with the
production worker loop (`configure_for_job { perform }`), and Rust runs
them once through `/rust_test/run_jobs`, all from that snapshot. The
gate compares every public table, the fakes' request logs and state,
the Redis keys and the SMTP mails. Columns that differ between the two
Rails runs are reported and ignored. Backtraces are compared by shape
(Ruby frames, `<Caused>` markers).

| Case | Tags | Finds |
|---|---|---|
| stream | 16 stream item tags (create, generate, `StreamItem.generate_or_update`, cache invalidate) | topic items written as a just-saved record, not a loaded one |
| stream_clear | 4 clear and partially-clear tags | - |
| courses | 12: invite, re_send, touch_admins, section moves, `EnrollmentState` jobs, `run_call_backs_for`, mastery paths, `User#update_root_account_ids` | `users.preferences`, enrollment state lock_version, from_name, Reply-To id, SMTP trailing line |
| homeroom | `Account.invalidate_inherited_caches`, `Course#sync_homeroom_enrollments` | `users.preferences` |
| messaging | broadcast_messages, ResetBounceCounts, broadcast_report_notification, `Alerts::DelayedAlertSender` | - |
| conversations | process_new_message, out-of-office replies, OTP by SMS gateway | stream item id sequence |
| gradebook_bad_csv | `GradebookImporter.create_from`, `Attachment#infer_encoding` | RetriableError, CSV error messages |
| gc_instfs_dup | `ContentExportContextType.delete_content` with an InstFS duplicate failure | download fallback, report message, backtrace |
| captions | `MediaObject#request_captions`, the three `VideoCaptionService` steps, `update_title_on_kaltura`, `updated_viewed_at_and_retrieve_details` | Kaltura session count, job context in `capture` |

## What was wrong

- **No `Delayed::RetriableError`.** inst-jobs runs `:retry` (or `:error`
  on the last attempt) and Canvas reports it at `:info`/`:warn`, so no
  BackgroundJob ErrorReport is written. `JobError::retriable` now skips
  that report. `caused_by` chains the cause the way
  `ErrorReport::Reporter#log_exception` does: "msg caused by cause"
  and a `<Caused>` line in the backtrace. `GradebookImporter` raises it
  for a malformed CSV, with Ruby's CSV messages ("Any value after
  quoted field isn't allowed in line 3.").
- **`Canvas::Errors.capture` inside a job had no job context.** Rails
  reads `Delayed::Worker.current_job` (set by `configure_for_job` around
  perform and failure handling) and `Thread.current[:context]` (set by
  Canvas' `around(:perform)` only). The worker now keeps both as
  task-locals. `error_report::with_job_context` merges them as
  `tags.merge(extras)` does. The permanent-failure handlers see the
  attempt that `reschedule` counted. GC captures come from
  `Parallel.each(in_threads:)` threads, so they use
  `capture_in_thread` without context. The copyworker gate missed this,
  because `Delayed::Testing.drain` never sets `current_job` and the
  gate did not compare those reports' data.
- **Export GC with an InstFS duplicate failure** reported "error after a
  write". Rails rescues `InstFS::DuplicationError`, downloads the file
  through an internal access URL (5 tries) and uploads it again.
  `purge::duplicate_file` and `access_url` now do the same, and a
  failed download raises `Attachment::FailedResponse` ("Expected 200,
  got 404: ...").
- `User#update_root_account_ids` did not write `preferences: {}`
  (the reader stores `{}` on save).
- `Course#re_send_invitations!` did not run the enrollment's
  `after_save` state recalculation.
- `outgoing_email_default_name` ignored `outgoing_mail.yml`'s
  `default_name`.
- The Reply-To address used the local message id for the default
  shard. `Shard.short_id_for(message.global_id)` gives `S~L` on any
  real shard.
- The SMTP client added a blank line after a body that already ended in
  CRLF.
- Conversation stream items were upserted insert-first, which takes a
  value from the id sequence even on an update. `generate_or_update`
  updates first.
- Topic stream item jobs wrote timestamps as a just-saved record would
  (`StreamTimes::Fresh`). A job loads the topic, so the fix uses
  `Loaded`.
- `request_captions` started two Kaltura sessions and the ready
  caption check one (Rails: one and two).
- clone_url reports: the 404 message is the body head, not the upload
  error text. `body` is present only for a `CanvasHttp::Error` raised
  with a message.

## Checks

- `cargo test -p canvas-jobs --lib` against a private migrated database
  on the slot-16 Postgres: 64 passed. The `canvas-web` csv,
  gradebook_import and garbage tests: 5 passed.
- `write-safety/check.py`: 654 flags before and after, none new in the
  files this wave changed.

## Left

- **Five tags have only a w28 fixture gate**: `ZipFileWorker#perform`,
  `ContentMigration#queue_migration`, `Course#ingest_horizon_content`,
  `Courses::HorizonService.convert_course_to_horizon` and
  `Tii::LtiAttachmentFixer#monitor_and_fix`. The fixtures compare the
  handler's output, not every table. The first four need a migration
  world and the last needs a Turnitin fake.
- **Other `RetriableError` raisers are not ported**: the DeveloperKey
  `manage_external_tools_multi_shard` rescue, CourseCopyWorker on
  `InstFS::ServiceError`/`RecordInvalid`, the MaterializedView
  replication timeout, AutoGrade retries, GradeCalculator and SLM
  deadlock retries, and `Message::Queued` `QueuedNotFound`. They need
  `JobError::retriable` at their raise sites.
- **`Attachment.current_root_account`**: Rails infers
  `root_account_id` for legacy attachments with a null one, and Rust
  does not. The gc case seeds the column.
- **Digest summaries** still hardcode the "Instructure Canvas"
  from_name (`messaging/digest.rs`). Rails uses the root account
  setting or `HostUrl`. This is not gated.
