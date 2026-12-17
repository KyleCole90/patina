# Wave 29 jobs-export (slot 5)

Content export jobs that only the Rails worker ran at cp28.

## Counts

Failing examples under `RUST_JOBS_ONLY=1`, from the cp28 list:

|Spec|Before|After|
|---|---|---|
|spec/apis/v1/content_exports_api_controller_spec.rb|10|1|
|spec/selenium/offline_contents/offline_contents_spec.rb|2|0|
|spec/selenium/content_migrations/content_exports_spec.rb|0|0|

The one failure left is `content_exports_api_controller_spec.rb:1385`
(download URL host for test environments). The test expects a host
that only the external test server has. It was failing before this
work and is outside this area.

## Commits

- `3459613cffe` Fix selective CC and zip ContentExport#export parity.
  Selective CC export (modules, module items, rubrics, outcomes, graded
  discussion assignments), zip export policy, selection, unreadable-file
  error report, and timestamps in the course time zone.
- `4048b1bd738` Port EpubExport and WebZipExport jobs to Rust.
  `cartridge/epub.rs` adds the export, generate, convert_to_epub,
  convert_to_offline_web_zip and mark_exported chain for both classes, and
  `on_permanent_failure` marks the export failed.
  `ContentExport#export` now enqueues `mark_exported`, as Rails does in
  its `ensure` block, and no longer writes `epub_exports` directly.

## Gates

- Rails-vs-Rust archive parity, with harnesses in
  `/scratch/wave29/jobs-export/` (deleted when the wave closed):
  - Part A: 8 of 8 scenarios match.
  - Part B: 3 of 3 scenarios match. These are the module-sorted ePub,
    the content-sorted ePub, and the web zip with `course-data.js`.
  - Both parts: 0 delayed jobs and 0 failed jobs left.
- Negative control: a wrong ePub `mimetype` fails the Part B gate.
- write-safety: 0 fallbacks after a write.
- `every_tag_has_one_owner`: passes.

## Parity notes

- The `progresses` table has no `started_at` column. `job_progress.start`
  moves only from `queued` to `running`.
- The ePub `dc:identifier` is a v4 UUID, the same format as Rails'
  `SecureRandom.uuid`.
- For a quiz with no assignment, `assignmentExportId` is
  `create_key(nil)`, the key of the empty string, not null.

## Left

Nothing in this area.
