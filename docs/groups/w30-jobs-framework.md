# Wave 30: jobs-framework (slot 2)

These are the cp29 part 3 rows "jobs framework" (failed jobs need
BackgroundJob ErrorReport rows and `last_error` parity) and
"jobs-grading" (a Kinesis failure fails the Rust job, and the heartbeat,
InstFS snapshots and cross-shard LiveEvents ids need a gate).

## Result

| Item | Before (cp29) | After |
|---|---|---|
| ErrorReport row per failed job attempt (`before(:error)`) | none written | written; 0 diffs against Rails |
| `Progress::Work` ErrorReport and the progress message | `Unexpected error, ID: unknown` | report written; message carries its global id (`ID: 1340000000000007`, same as Rails) |
| `failed_jobs.last_error` / retried `delayed_jobs.last_error` | message only | message line identical, then Ruby-shaped backtrace lines |
| Exception class (`ErrorReport#category`) | none | `JobError.class`: RuntimeError, ArgumentError, TypeError, `Delayed::Backend::JobExpired`, `ActiveRecord::StatementInvalid`, EmailWorker's `ArgumentError` |
| JobExpired message | `job expired at Some(2026-...)` | `job expired at 2026-06-15 11:00:00 UTC` |
| Job on a Kinesis failure (HTTP 500, rejected records, throttled, endpoint down) | job fails | job succeeds; sends, retries and drops match Rails |
| LiveEvents ids for a job whose `shard_id` is another shard | job's shard base, `Account.default` read on that shard | default shard, as Rails |
| `get_web_snapshot` with InstFS | not exercised | gated: identical InstFS upload (bytes, content type), no local thumbnail |
| `get_web_snapshot` version YAML (`url` order) | `url` after `body` | after `workflow_state`, as `validate_single_submission` reads it |
| Gate cases | - | 8 of 8 PASS, 0 diffs |

## Commits

| SHA | What |
|---|---|
| `2744babd536` | Item 1. `canvas_jobs::error_report` (new): `job_fields` builds `CanvasErrors::JobInfo` plus `team_context`, and `log_exception` writes `ErrorReport::Reporter#log_exception`. `JobError` gains `class` and a `backtrace`, captured at construction and shaped like Ruby (`file:line:in 'fn'`; a frame without debug info names its crate as the file). The worker writes the report on the job's shard for every failure except RecordNotFound, which is `:warn`. It stores `message\nbacktrace` in `last_error`, and `Progress::Work` failures write their own report. `Kernel.raise` follows Ruby's argument rules. The server registers the `unknown-…@instructure.example.com` email. EmailWorker delivery errors keep Ruby's class. |
| `65088145871` | Snapshots. `web_snapshot.rs` makes no local thumbnail when `store_attachment` uploaded to InstFS. The `Screenshot` version order in `db/submissions_grading.rs` places `url` after `workflow_state`, because Rails' `before_save :validate_single_submission` reads `self["url"]`. Both were found by the new gate cases. |
| `60b0c1f4d09` | Item 2. `live.rs`: `Kinesis::put` behaves like `LiveEvents::AsyncWorker`. It retries 3 times like the SDK on 5xx and network errors, then logs and drops. A rejected record is resent 3 times and then logged. Throttled records are dropped, because `Setting.get` returns a String, so `retry_throttled_events` is always false. Missing env credentials are logged rather than raised. `job_context` reads `Account.default` and the shard base from the default shard. |

## Gates

The harness is in `/scratch/wave30/jobs-framework/gate/` and is not
committed, because it needs Docker and the Rails image. `infra.sh`
creates the `--internal` network `w30-fake-2` (198.18.232.0/24) with its
own Postgres, Redis and a loopback Kinesis fake (`fake_kinesis.py`, with
the modes ok, http500, record_error and throttle). It also runs the
w29 screencap and page fake (`fakes_snap.py`) and the gaps-external
InstFS HS512 fake (`fakes_ext.py`, port 9003). Outbound traffic was
checked as blocked: `curl 1.1.1.1` could not connect and DNS failed.
Nothing was sent to an external host.

- `seed.rb` creates a schema shard (`w30_shard2`) next to the default
  shard (134). It enqueues 11 jobs:
  - `Kernel.raise` with a string, with `max_attempts: 3`, with
    `ArgumentError`, expired, and stranded at priority 5.
  - A `Progress::Work` job whose `Kernel.raise(progress, msg)` raises
    TypeError.
  - A `get_web_snapshot` on a deleted Submission (RecordNotFound).
  - Two heartbeats: one on the default shard and one with
    `shard_id` = shard 2.
  - `users_bulk_updated` for 2 users.
  - `get_web_snapshot` for an `online_url` submission. An `inst_fs`
    PluginSetting is present; InstFS is enabled only where the case
    mounts `credentials.test.yml` with `inst_fs`.
- `run_rails.rb` runs the production worker loop
  (`configure_for_job { perform }`), locking as `spec run_jobs` like the
  Rust drain. Rust runs `POST /rust_test/run_jobs` with
  `X-Canvas-Rust-Jobs-Only: 1`.
- `gate.py` runs each case as Rails twice and Rust once from the same
  snapshot, with the id sequences reset. It compares every public table.
  Only the pid in `error_reports.data` is normalized. Backtraces compare
  as the message line plus a check that every trace line has Ruby's
  `path:line:in 'label'` shape. The gate also compares the fake's
  accepted records exactly, and the multiset of events sent (each
  attempt counts), because Rails batches by thread timing.

| Case | Result |
|---|---|
| unconfigured (no LiveEvents) | PASS. 7 error reports, 5 failed_jobs, the retry row (`run_at` +6s), the progress message, and the RecordNotFound job deleted without a report. |
| ok | PASS. 4 of 4 records, including shard 2's heartbeat `job_id` 1340000000000017 and `root_account_id` 1340000000000003. |
| http500 | PASS. 16 sends (4 records x 4 attempts), 0 records, the jobs succeed. |
| record_error | PASS. 16 sends, 0 records. |
| throttle | PASS. 4 sends, no retries. |
| down (closed port) | PASS. 0 sends, the jobs succeed. |
| snapshot (screencap service, local storage) | PASS. 5 records, 1 screencap call, attachment and thumbnail rows, version YAML. |
| instfs_snapshot (plus InstFS) | PASS. 1 InstFS upload (same sha256, `image/png`, 0 auth failures), no thumbnail row. The upload filename is compared by basename, because Rails sends its per-job tmpdir path. |

Other checks:

- **Snapshot negative control:** the pre-fix binary (`60b0c1f4d09`)
  fails snapshot (`versions_0[2].yaml`) and instfs_snapshot (also
  `thumbnails: rows rails=0 rust=1`).
- **Gate 4:** one mutant build, with no report written, the job's shard
  used for LiveEvents ids, and a Kinesis error failing the job. It failed
  unconfigured (`error_reports: rows rails=7 rust=1`), ok (`records
  differs`) and http500 (`failed_jobs: rows rails=5 rust=8`). The source
  was restored (`grep MUTANT` finds 0), and the clean binary passed again.
- **Unit tests:** `cargo test -p canvas-jobs --lib` (gate profile)
  passed 64 of 64. New tests: `kernel_raise_matches_ruby`,
  `rust_frames_become_ruby_backtrace_lines` and
  `last_error_is_the_message_then_the_backtrace`.
- **Write safety:** `write-safety/check.py` found 0 fallbacks after a
  write.
- **RUST_JOBS_ONLY=1 spec sample** (slot 2, check-suite ids): 560 of
  560 passed on the item 1 and 2 binary (`rust/runs/w30-jf-jobsonly`),
  and 560 of 560 again on the snapshot-fix binary
  (`rust/runs/w30-jf-jobsonly2`). The files were:
  - `content_exports_api_controller_spec`
  - `outcome_imports_api_controller_spec`
  - `progress_api_spec`
  - `quiz_statistics_api_spec`
  - `jobs_v1_api_spec` and `jobs_v2_api_spec`, which read
    `failed_jobs.last_error`
  - `submissions_api_spec` (EmailWorker)
  - `selenium/admin/site_admin_jobs_spec`

  No `delayed_jobs` or `failed_jobs` rows were left at the end.

## Left

- **InstFS upload filename:** Rails sends the snapshot's full tmpdir
  path as the multipart filename, and Rust sends the basename. InstFS
  stores it, but Canvas never reads it back.
- **Backtrace frames:** they can't match Ruby line for line, because
  they are Rust frames. The gate checks the message line and the
  backtrace shape. Gate-profile binaries have no debug info, so frames
  read `crate:0:in 'path::fn'`.
- **Exception classes:** `JobError::new` defaults to RuntimeError.
  Handlers that port a Ruby raise of another class should use
  `JobError::raised(class, msg)`. The ones gated so far are listed
  above.
- **`Delayed::RetriableError`:** Rust has no equivalent. In Rails it
  runs `:retry` callbacks and writes a `:warn` report (no ErrorReport
  row).
- **EmailWorker class change:** the `delivery_error` change in
  `2744babd536` was type-checked and built by the commit guard. The
  copyworker gate (`rust/scripts/w29-jobs-copyworker`) still skips
  BackgroundJob rows. It can now stop skipping them.
