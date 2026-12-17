# Wave 29 jobs-grading-tail (slot 6)

The grading job tail from cp28 Part 3: the GradebookImporter override
columns, and the job tags that the Rust worker gave to Rails whenever
LiveEvents or CutyCapt was configured.

## Counts

|Item|Before|After|
|---|---|---|
|`gradebook_uploads_spec.rb` failures under `RUST_JOBS_ONLY=1`|2|0|
|Tags left to Rails when LiveEvents or CutyCapt is configured|6|0|

Before this work, `services.rs` registered the 5 LiveEvents tags and
`Submission#get_web_snapshot` only when no `live_events.yml`,
`cutycapt.yml`, `dynamic_settings.yml`, Consul, or credentials file
could configure them. Now Rust registers them in every case.

## Commits

- `0f853453770` Handle override scores and statuses in GradebookImporter.
  This commit adds the `Override Score` and `Override Status` columns
  (overall and per grading period), the current scores and custom
  statuses, and the `override_scores` and `override_statuses` JSON with
  the grading periods.
- `7a67db61edf` Port LiveEvents bulk jobs and web snapshots to Rust.
  - `live.rs`: the Kinesis config, the job context, and batched
    `PutRecords` (500 records or 5 MB per batch; records over 1 MB are
    dropped). Its `emit` signature is unchanged. A new `stringified`
    helper matches `post_event_stringified`: it drops nil body values
    and stringifies `*_id`/`*_ids`.
  - `services/live_events.rs` ports these payloads:
    - `assignments_bulk_updated`, `submissions_bulk_updated`,
      `users_bulk_updated` and `attachments_bulk_deleted`, from
      `get_*_data` and `amended_context`.
    - `ResendPlagiarismEvents.trigger_plagiarism_resubmit_by_time`: the
      strand advance, the `resend_scope` union for `only_errors`
      false and true, and `context_for_event`.

    Bulk rows come in heap order with no ORDER BY, because Canvas'
    `find_each` batches with `COPY (SELECT ...)`. Rails emitted users
    and attachments out of id order in the gate.
  - `services/web_snapshot.rs` ports `CutyCapt`:
    - Config from DynamicSettings, then `config/cutycapt.yml`, then the
      `screencap_service` credential.
    - `verify_url`: allowed schemes, the domain blacklist with
      subdomains, and DNS plus CIDR checks.
    - Capture through the screencap service (`request_checked`, the
      `X-API-Key` header) or through the local binary (`DISPLAY`,
      `cuty_arguments`, a timeout of `timeout / 1000` seconds).
    - The attachment on the Submission. It is deduplicated by MD5 like
      AttachmentFu and gets the `:thumb` thumbnail through the reused
      `submit_homework` helpers.
    - `attach_screenshot` through `save_submission_with_callbacks`, then
      the observer's `submission_created` or `submission_updated` event.
  - `submissions_grading.rs`: in Rails, `submitted_at ||= now` reads
    through the `submitted_at` reader, which backfills `updated_at`
    when a submission type is set. The shared save now does the same.

## Gates

- Unit tests: 6 of 6 pass. They cover StringifyIds, `String#truncate`,
  bulk id parsing, `cuty_arguments`, `verify_url` (schemes, domains, and
  IPs, including `[::1]`, which the default blacklist allows), and
  enabled/disabled config.
- `write-safety/check.py`: 0 fallbacks after a write.
- Parity gate (`/scratch/wave29/jobs-grading-tail/partb/gate.py`):
  - The gate runs on the `--internal` network `w29-fake-6`
    (198.18.206.0/24) with its own Postgres, Redis, and fakes
    (`fakes_server.py`: Kinesis on 4567, screencap on 8081, a page on
    8080). Outbound traffic was checked as blocked (`Network is
    unreachable`). Nothing was sent to an external host.
  - Rails seeds once. Then, for each case, the gate runs Rails twice
    and Rust once from the same snapshot. It compares every public
    table (columns that differ between the two Rails runs are ignored),
    the Kinesis records, the screencap requests, the stored files by
    MD5, and the fake cutycapt log. Thumbnails are compared by presence
    only, because ImageMagick stamps them with timestamps.
  - The seed has 16 jobs: heartbeat, the 4 bulk tags (ids and
    ActiveRecord arguments, a missing id), 3 resends, and 7 snapshots.
    - The resends are `only_errors` false, `only_errors` true, and a
      future strand member that the first resend advances.
    - The snapshots are: success, HTTP 500, `127.0.0.1`,
      `169.254.169.254`, `sub.blocked.test`, `file://`, and an
      unsubmitted submission with a URL.
  - Results:
    - `configured` (Kinesis plus screencap service): PASS. 16 of 16
      Kinesis records, 3 of 3 screencap requests, 34 tables.
    - `unconfigured`: PASS. No traffic, the strand advanced, 33 tables.
    - `local` (cutycapt binary `configs/fake_cutycapt.sh`, `DISPLAY`,
      custom delay, timeout and lang): PASS. 17 of 17 records, the same
      binary arguments, 34 tables.
- Gate 4 negative control: I copied the clean binary aside, then
  mutated `context_role` in the plagiarism context and the snapshot
  attachment's `category`, and rebuilt. `configured` then failed with
  "kinesis differs" and `attachments[2,3].category`. I reverted both
  mutations (`grep` finds neither string), restored the clean binary,
  and landed the reverted source.
- Part (a) gates are listed in
  `/scratch/wave29/jobs-grading-tail/HANDOFF.md`. Selenium
  `gradebook_uploads_spec.rb` passed 28 of 28 in rust mode and 28 of 28
  in external mode.

## Left

- Kinesis send failures fail the Rust job, as the existing `emit`
  already did. Rails posts from an async thread, so the Rails job still
  succeeds when Kinesis is down. I kept the existing Rust behavior.
- Neither of these paths was exercised, because the test environment
  has neither:
  - InstFS storage for snapshots. With InstFS, the code calls
    `store_attachment` and skips MD5 deduplication.
  - Cross-shard global ids. Ids use `current_shard_id`, as `emit` did.
