# w32 jobs-tail (slot 9)

Job parity left over from w31 jobs-gates: the remaining
`Delayed::RetriableError` raisers, full-DB gates for the five tags that
had only a w28 fixture check, `root_account_id` inference for legacy
attachments, and a `RUST_JOBS_ONLY=1` spec sample.

## Result

| Measure | Before | After |
|---|---|---|
| w32 gate (`rust/scripts/w32-jobs-tail`, 20 cases) | 12 of 19 on the first build (b1) | 18 of 20. copy_plain and copy_template fail on course-copy rows that predate this wave (Left) |
| Tags with only a fixture-level check | 5 | 0 (each has a full-DB case that passes) |
| `RetriableError` raisers not ported | 6 | 0 reachable in this build (3 ported, 3 unreachable in OSS, see below) |
| Mutation control (G4) | - | A 6-mutation build passes 0 of the 9 cases it touches |
| write-safety `check.py` | 0 | 0 |
| `RUST_JOBS_ONLY=1` sample (slot 9, check-suite ids) | - | 81 of 81 passed |

## Landed

- `5c17456ab6f` Retry jobs where Rails raises RetriableError
- `fb32defb7da` Match Rails on migration job failures
- `8e69c15dcfa` Run the Tii attachment fixer and set root accounts
- `2c5e8a146fe` Add the w32 jobs-tail gate

All four were made from `a3568e0d433` and 3-way merged onto rust-port by
`commit-paths.sh`. The landed files match the gated source; the only
difference is upstream's one-line `init_statsd` export in
`job_handlers.rs`.

Other checks: write-safety `check.py` reports 0 fallbacks after a write.
`cargo test -p canvas-jobs --lib` (gate profile, `--test-threads=1`, on
`canvas_test_9`) passes 64, with 0 failed and 2 ignored.

## RetriableError raisers

| Rails raiser | Rust | Gate cases |
|---|---|---|
| `DeveloperKey#manage_external_tools_multi_shard` and `_in_region` (`rescue; raise Delayed::RetriableError`) | `tool_jobs.rs`: a failed per-shard enqueue raises `RetriableError` with the bare class message, its cause kept | devkey_fail (an injected insert failure on the shard job: the job is rescheduled, attempts 1, run_at +6s, no report), devkey_ok |
| `CourseCopyWorker` `rescue InstFS::ServiceError, ActiveRecord::RecordInvalid` | `importer.rs`: `fail_with_error!`, then `RetriableError` with the message. `cm.save!` on a migration with invalid date-shift options raises the Rails `RecordInvalid` | copy_template_invalid, copy_missing_source (any other error is re-raised) |
| `GradeCalculator` deadlocks (course or grading-period scores, assignment-group scores) | `db/src/retriable.rs` marks a `40P01` from those upserts; `From<sqlx::Error> for JobError` turns the mark into `RetriableError` with Rails' message | grades_course_deadlock, grades_group_deadlock, grades_ok |
| `SubmissionLifecycleManager` unique violation and deadlock | the same mark on both submission upserts (`23505`, `40P01`) | slm_unique, slm_deadlock, slm_ok |
| `DiscussionTopic::MaterializedView` replication timeout | not ported | `wait_for_replication` needs a secondary replica. Without one (any single-database install, and test) it returns true, so the raise can't happen |
| `AutoGradeOrchestrationService` | not ported | in this build `CedarClient` has no `grade_essay`, and evaluating the rescue clause names `InstructureMiscPlugin`, which raises `NameError`, so `retryable` is never true |
| `Message::Queued` `QueuedNotFound` | not ported | `DeliverWorker` loads the message when the job is deserialized. A missing row fails there (`Delayed::Backend::RecordNotFound`), so `QueuedNotFound` needs the row to vanish between that load and `Queued#message` |

Fault injection: each failing case has a `cases/<case>.sql` that adds a
trigger raising the SQLSTATE through `w32_fail()`. Rails and Rust run on
the same snapshot, trigger included.

## Full-DB gates for the fixture-only tags

| Tag | Cases | Found and fixed |
|---|---|---|
| `Canvas::Migration::Worker::ZipFileWorker#perform` | zip_import, zip_missing | Text files didn't get `delay.infer_encoding` (encoding stayed null). With no file, Rails raises `NameError` (`settings` is undefined in ZipFileWorker), not "File required"; Rust now raises the same. The error path now uses `fail_with_error!` (issue, report, progress), and `on_permanent_failure` adds the second report |
| `ContentMigration#queue_migration` | queue_migration (blocked and re-queued, out of retries, unblocked) | none |
| `Course#ingest_horizon_content` | horizon_ingest | Rails fails with `NoMethodError` (`PineClient.allowed_attachment_content_types` is undefined in this build), and Rust now raises the same |
| `Courses::HorizonService.convert_course_to_horizon` | horizon_convert | none (the case needed the 2026 partitions) |
| `SupportHelpers::Tii::LtiAttachmentFixer#monitor_and_fix` | tii_fix, tii_gone | The fixer was a no-op in Rust. It now runs `Turnitin::AttachmentManager.update_attachment`: the signed outcomes POST, the original-file download from the loopback fake, and the attachment update (filename, size, md5, user, root account, `infer_encoding`). It then sends the fixer's Success or Error mail. A response without `Content-Disposition` raises `OriginalSubmissionUnavailableError` |

`fake_tii.py` is the Turnitin fake. It records each request and checks
the OAuth 1 signature. Every Rails and Rust run talks only to fakes on
the `--internal` network.

## root_account_id for legacy attachments

`Attachment#set_root_account` gives a null `root_account_id` the job's
`Attachment.current_root_account`. Jobs have no account column, so that is
`Account.default`. Rust now does the same where a job saves an existing
attachment: both garbage-collector child saves and the Tii fixer update.
Case gc_null_root covers it: a deleted child and a copied child both get
account 1, and the broken root stays null (Rails writes it with
`update_all`).

## Other fixes found by the copy cases

- `CourseCopyWorker` finds the source course before it exports. A missing
  one raises `ActiveRecord::RecordNotFound` with Rails' message. Before,
  Rust exported nothing and failed the migration quietly.
- `ContentExport#set_global_identifiers`: only CC export types use global
  identifiers, and only while no earlier export of the course used local
  ones. Template exports were wrongly global, which changed every
  migration id they wrote.
- After a course-copy export, the migration's progress is the exporter's
  last step (93, halved for `import_immediately`, so 46.5).
- `Auditors::Course.record_copied` stores global course ids and the job
  id as `request_id`.
- A cached template export is linked to the migration
  (`content_migration_id`).
- The retry rescue's `Canvas::Errors.capture_exception(:course_copy, e,
  :warn)` writes no ErrorReport, so Rust writes none. Only the
  `content_migration` issue reports remain.
- `MessageDispatcher` batch: a missing message raises
  `MessagesInBatchNotFound` (class only; not gated).

## Gate

`rust/scripts/w32-jobs-tail` is the w31 jobs harness on slot 9:
`--internal` network `w32-jobs-tail-net` (198.18.249.0/24), its own
Postgres (`canvas_test_9`) and Redis, the external fakes, an SMTP fake and
the Turnitin fake. Each case is snapshotted once, then run by Rails
twice and by Rust once. The gate compares every table, job, report, mail
and fake request, and ignores only columns where the two Rails runs
differ. A backtrace in a fixer error mail is normalized, along with its
Content-Transfer-Encoding: Mail switches to quoted-printable once a line
passes 998 characters, so the encoding follows the backtrace length.

## Mutation control (G4)

One mutant build of the final source, gated on the 9 cases it touches.
The source was then restored: `git diff` matched the pre-mutant diff, and
`grep MUTANT` finds 0.

| Mutant | Caught by |
|---|---|
| M1: `retriable::message` returns None | grades_course_deadlock, grades_group_deadlock, slm_unique, slm_deadlock (a BackgroundJob report, and `last_error` shows the driver error) |
| M2: the DeveloperKey rescue raises a plain error | devkey_fail (a report Rails doesn't write) |
| M3: no retry for `RecordInvalid` | copy_template_invalid (3 reports instead of 2) |
| M4: fixer subject "TurnItInFixer Succes" | tii_fix (mail) |
| M5: copied GC child keeps a null root account | gc_null_root (`attachments.root_account_id`) |
| M6: zip import skips `infer_encoding` | zip_import (`attachments.encoding`) |

The clean build (b3) passes 18 of 20.

## RUST_JOBS_ONLY=1 sample

Slot 9, check-suite ids, b3 binary, run from the shared checkout
(`rust/runs/w32-jt-jobsonly`):

| Spec | Result |
|---|---|
| `spec/apis/v1/content_migrations_api_spec.rb` (ZipFileWorker, queue_migration, CourseCopyWorker) | 59 of 59 |
| `spec/apis/v1/developer_keys_spec.rb` (tool sync jobs) | 13 of 13 |
| `spec/selenium/content_migrations/course_copy_spec.rb` | 9 of 9 |

The Rust server logged 0 panics. At the end, `delayed_jobs` and
`failed_jobs` were empty. The jobs audit lists one failed job:
`MediaObject#retrieve_details_ensure_codecs` raised Rails' "undefined method
'[]' for nil" (Kaltura is unconfigured in test). That job is outside this
area.

## Left

- **Course copy at full-DB level** (copy_plain and copy_template). Plain
  and template copies both differ in the same rows:
  - the exported overview attachment (`overview.json`, `unknown/unknown`,
    `processed`, no user)
  - `content_exports.settings` (HWIA, `attachments: {}`, `errors: []`)
  - `migration_settings` key order
  - the destination course's `settings` and `lti_context_id`
  - the source root folder and the media folders
  - the late policy row
  - the wiki title (`"<course> Wiki"`)
  - `wiki_pages.editing_roles` and `user_id`

  w29's copy gate compared fewer tables. This needs a course-copy owner.
  Template copies also differ in export size: Rails writes the converted
  JSON.
- **Other Tii fixers** (MD5, 2305, Shard, Assignment, StuckInPending,
  ExpiredAccount) still don't run their fix bodies or send the notify
  mail.
- **Course copy through InstFS**: the course-copy path stores through
  LocalStore only, so the `InstFS::ServiceError` branch is ported but has
  no gate case.
- **Invalid date-shift options** are handled on the template path (and
  the initial save). The other `cm.save` calls in the import path don't
  check them.
- **root_account_id inference** covers the garbage collector and the Tii
  fixer. Most other job writes to attachments are `update_all` in Rails
  too, but they were not audited one by one.
- Digest summaries still hardcode the from_name (from w31).
