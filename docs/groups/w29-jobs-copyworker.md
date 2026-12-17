# w29 jobs-copyworker (slot 3)

Ported `Services::SubmitHomeworkService::CopyWorker#perform` and
`SubmitWorker#perform` (plus both `on_permanent_failure` hooks) to
`rust/crates/web/src/job_handlers/grading/submit_homework.rs`.

## Counts

| | before | after |
|---|---|---|
| cp28 `RUST_JOBS_ONLY` check-suite failures owned by this area | 45 | 0 |
| `served="proxy"` in those 45 | n/a | 0 |
| delayed_jobs / failed_jobs audit rows left | n/a | 0 / 0 |

## SHAs

- `9006db82b75` Port SubmitHomeworkService CopyWorker and SubmitWorker
- `fa928addf2f` Bridge CanvasHttp.get mocks to Rust jobs in tests
  (the coordinator landed `spec/support/external_server.rb` from
  `/scratch/wave29/jobs-copyworker/external_server_http_callback.patch`)
- wrap-up commit with this report: fixes the
  `parses_copy_worker_and_submit_worker_structs` unit test fixture.
  `\` line continuations stripped the YAML indentation, and the
  Progress tag must be the scalar `!ruby/ActiveRecord:Progress 202`.
  This was a test-only bug: Gates 1 and 2 already passed on real Rails
  YAML.

## Gates

- Write safety: 0 fallbacks after a write.
- Gate 1 (`rust/scripts/w29-jobs-copyworker/run.sh`): 12/12 identical
  across all `public` tables, stored file bytes, and job-table effects.
  It fakes HTTP on an isolated `--internal` TEST-NET-3 network, so
  nothing is sent externally.
- Gate 2: the 45 examples pass under `CANVAS_RUST_JOBS_ONLY=1`
  (45/45, 208 served by Rust, 0 by the proxy, 0 panics). They also pass in
  plain Rails mode with the landed `external_server.rb` (45/45).
- Unit tests: `canvas-jobs every_tag_has_one_owner` 1/1,
  `canvas-web submit_homework` 4/4, `canvas-web table_tests` 1/1.
- Gate 4 negative control: with `files::mark_attachment_available`
  skipped, Gate 1 drops to 7/12. It catches `copy_success`,
  `copy_redirect`, `copy_overwrite_dup`, `copy_rename_dup`, and
  `submit_success` on `attachments.file_state`
  (`available` vs `deleted`). The source was restored, and the clean
  binary is `/scratch/wave29/jobs-copyworker/canvas-server.clean`.

## Left over

- `EmailWorker` `upload_failed` emails are not compared under
  `rails runner`, because the runner sends mail via `:smtp`, not `:test`.
  The `submit_failure` case still checks that the job is queued.
