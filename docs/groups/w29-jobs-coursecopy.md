# w29 jobs-coursecopy (slot 4)

Course copy and content migration parity for the Rust job worker:
`CourseCopyWorker#perform`, `ContentMigration#import_content` and
`CC::Importer::CCWorker#perform`.

## Counts

| Measure | Before (cp28) | After |
|---|---|---|
| Check-suite examples failing under `RUST_JOBS_ONLY=1` in this area | 33 | 0 |
| `Fallback(` sites in the changed files | 0 | 0 |
| write-safety findings | 0 | 0 |

## Landed

- `dcdf2e0e6a2` Match Rails course copy export and import in Rust
  (`rust/crates/web/src/cartridge/{export,importer,links}.rs`)

The work was built on `a6d81ac21a4`, rebased onto `3459613cffe`
(jobs-export touched the same three files), rebuilt, and gated again
before it landed.

## What changed

- Export: `course_settings.xml` now carries `tab_configuration` (tool and
  nav menu link tabs as migration IDs), the direct course columns and the
  clonable `courses.settings` keys, including `lock_all_announcements`.
  `events.xml` carries `all_day_date`, `rrule`, `series_uuid`,
  `series_head` and `blackout_date`. Context controls go to
  `lti_context_controls.xml`, and BLTI includes the LTI 1.3 fields. Outcomes
  linked into the course's root group are exported.
- Import: the explicit copy options and `migration_ids_to_import.copy` are
  separated, as in `CourseContentImporter`. Date shifts fall back to the
  data's date bounds and the destination course dates, and
  `all_day_date` is shifted. Selective copies resolve submodules and linked
  module items, as `ContextModuleImporter` does. A backing assignment is
  created for a quiz only under Rails' conditions. Discussions keep the
  rating, sort and expand fields. LTI 1.3 tools and context controls are
  imported, tab configuration and settings persist, and
  `lock_all_announcements` locks announcements.
- `links.rs`: `DateShiftOptions::from_settings` parses the same date formats
  Rails accepts.

## Gates (after the rebase)

- Gate 1, `/scratch/wave29/jobs-coursecopy/gate1_parity.py`: Rails and Rust
  produced identical rows, files and job effects on copies of the same DB
  for all 7 cases. `delayed_due` was 0 and `failed_jobs` was empty.
- Gate 2, slot 4 in rust mode with `CANVAS_RUST_JOBS_ONLY=1`:

| Spec | Result |
|---|---|
| `spec/apis/v1/courses_api_spec.rb:5788` | 30 examples, 2 failures, 1 pending |
| `spec/selenium/content_migrations/course_copy_spec.rb` | 9 examples, 0 failures |
| `spec/selenium/content_migrations/new_course_copy_spec.rb` | 10 examples, 1 failure |
| `spec/selenium/content_migrations/content_migrations_spec.rb` | 22 examples, 0 failures, 2 pending |
| `spec/selenium/content_migrations/new_content_migrations_spec.rb` | 20 examples, 0 failures, 2 pending |

The rust server logged 0 panics and 0 proxied requests. At the end of the
run, `delayed_jobs` and `failed_jobs` were both empty.

## Left, with reasons

None of these examples is in the check suite:

- `courses_api_spec.rb:5889` expects `Auditors::Course.record_copied` on an
  in-process RSpec mock, and `:5979` expects the same for
  `CourseLinkValidator`. When the job runs in another process, the mock
  can't observe it.
- `new_course_copy_spec.rb:130` also fails under Rails and in the cp28 rust
  run.

There are no spec patches.
