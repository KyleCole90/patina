# w29 jobs-blueprint (slot 2)

Blueprint course sync on the Rust job worker:
`MasterCourses::MasterMigration#perform_exports`,
`MasterCourses::MasterMigration.start_new_migration!` and
`MasterCourses::MasterTemplate#destroy_subscriptions`.

## Counts

| Measure | Before (cp28) | After |
|---|---|---|
| Check-suite examples failing under `RUST_JOBS_ONLY=1` in this area | 41 | 0 |
| `Fallback(` sites in the changed files | 0 | 0 |
| write-safety findings | 0 | 0 |

## Landed

- `fbca48deefc` Port blueprint sync MasterMigration jobs to Rust
  (`rust/crates/web/src/cartridge/{blueprint,export,importer,convert}.rs`,
  `cartridge.rs`, `job_handlers/courses.rs`, `job_handlers/courses/archive.rs`)

A Gemini worker started this work on `a6d81ac21a4`. An Opus worker
finished it. jobs-export (`3459613cffe`), the epub and course-copy-audit
commits (`4048b1bd738`, `d62312fb25b`) and jobs-coursecopy
(`dcdf2e0e6a2`) landed on the same files in the meantime. The work was
merged onto each of them in turn, then rebuilt and re-gated on
`2be421dc660`.

## What changed

- `cartridge/blueprint.rs` (new): the three job handlers and the
  sync logic:
  - The export context keys items with `MasterTemplate#migration_id_for`
    and applies the selective cutoff. It also writes the
    `master_content_tags` rows and the created and updated history.
  - The import side creates the child migrations and migration results.
    It applies restrictions and downstream changes, creates child content
    tags and processes deletions. It also syncs attachments and the
    syllabus.
  - `update_import_state` finishes the migration and sends the
    `Blueprint Sync Complete` and `Blueprint Content Added` notifications.
- `export.rs`: `run_content_export_with_master`. For a master export,
  `ExportSelection` is not selective, and `MasterExportContext` applies the
  `MasterMigration#export_object?` cutoff. `export_symbol` now matches
  `ContentExport#export_symbol?` (`selected_content.empty?`), so
  `copy_settings` and `syllabus_body` decide whether course settings and
  the syllabus are exported. An assignment backed by a topic, quiz or page
  shares that item's migration ID. Checkpoint `sub_assignments`,
  `reply_to_entry_required_count`, `course_paces.xml`,
  `enable_course_paces` and `external_tool_url` are exported.
- `importer.rs`: the master import context checks restrictions
  (`protected_columns_on_update`) and creates child tags across the
  content types. It also upserts SubAssignments and creates checkpoint
  submissions, which enqueues `touch_graders`. `publish_after_completion`
  offers `created` and `claimed` courses and records the `published`
  course audit event.
- Shared fixes that also apply to course copy, matching Rails:
  - Quizzes are converted only when `Qti.qti_enabled?` is true. The
    check, `qti_converter_absent`, moved to `cartridge::convert`.
  - `for_course_copy` includes `master_course_import`, as in
    `ContentMigration#for_course_copy?`.
  - `external_tool_tag` is any tag whose context is the assignment, not
    only tags with `tag_type='external_tool'`.
  - Topics are exported in `Course#discussion_topics` order.

## Gates (on `2be421dc660`)

- Gate 1, `/scratch/wave29/jobs-blueprint/gate1_parity.py` compares Rails
  and Rust jobs on copies of the same database:
  - empty sync: 0 diffs.
  - full and selective syncs: 1 diff each. Both diffs come from the
    harness, not from the port:
    - The child assignment list is ordered by `created_at`. Rust stamps
      one `now` for the whole import, so tied rows can come back in a
      different order.
    - The snapshot includes Rails' pending `clear_todo_list_cache`
      singleton from the full phase. The two job runners schedule it in a
      different order, so the leftover row differs.
- jobs-coursecopy's gate 1, run on slot 2 with this build: identical on
  all 7 cases.
- Gate 2, `both-modes.sh --only rust` with `RUST_JOBS_ONLY=1` on slot 2:
  all 41 target examples pass. The specs also run `courses_api_spec.rb:5788`
  and the whole `content_migrations_api_spec.rb`. Its `[1:3:8]` fails in
  cp28-jobs-rust and now passes. 7 examples fail, and the same 7 fail in
  `cp28-rust` (Rails jobs): `blueprint_lock_spec[1:1:1:3,1:1:1:4]`,
  `blueprint_courses_sync_history_spec[1:5:1]` and
  `content_migrations_api_spec[1:8:2:1-4]`. These specs expect copied
  quizzes. Neither Rails nor Rust copies a quiz in the test image, because
  the QTI converter is not installed there.

## Left

- Nothing in scope. The 7 quiz examples need `vendor/QTIMigrationTool`
  in the image, in both modes.
