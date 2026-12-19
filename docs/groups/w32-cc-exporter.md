# w32 cc-exporter (slot 10)

Opus medium. Common Cartridge export parity. The Rust exporter left content
out of the package, so package size and md5 differed from Rails. Every run
used slot 10 (canvas_test_7) with time frozen at 2026-12-12 12:00:30Z, and
nothing went to an external host.

The harness is in `/scratch/wave32/cc-exporter/`:

- `seed_cc.rb` builds course 2 "CC Full", which has every kind of content:
  assignments of each submission type, a graded and an ungraded topic, an
  announcement, pages, quizzes and banks, modules with each item type,
  rubrics, outcomes, grading standards, LTI tools, resource
  links, files in hidden and locked folders, media, an external feed and a
  calendar event.
- `cc_gate.py` runs four scenarios: `export` (full and selective, with
  `pkg_diff.py` comparing every entry), `copy` (a course copy into an empty
  course), and `import_rails` / `import_rust` (a CC import of each server's
  package with `import_immediately`).

## Result

| Gate | Before | After |
|------|--------|-------|
| Package diff, full + selective (`pkg_diff.py`) | 84 | **0** |
| Zip size | differs | equal |
| export scenario DB diffs | 4 | 3, all server-generated (see below) |
| copy scenario failures (DB diffs) | 50 (42) | 30 (25) |
| CC import of the Rails package (DB diffs) | not measured with a real import | 30 (24) |
| CC import of the Rust package (DB diffs) | not measured with a real import | 30 (24), the same tables as the Rails package |
| lti-content-tail `content` gate | 11 | 11 (9 are Rails' test-mode blueprint failure) |
| w29 six-domain suite (`run29.sh`) | all PASS | all PASS |

One run29 pass reported groups_collab as PROXIED. The Rust log shows that
POST served by Rust with a 200, so the harness's served-by log watch missed
its deadline. The rerun passed.

The import rows had no real baseline: before this wave the import scenario
used `import_immediately: false`, which stops after conversion. Imports of
the Rails and Rust packages now give the same tables and row diffs. That
supports the package equivalence, and every remaining diff is an importer
gap shared with course copy.

### Explained export diffs

- `attachments.md5` of the export zip: rubyzip stamps each entry with
  wall-clock mtime, so the md5 can never match. Names, order, sizes and
  every byte of every entry do match.
- `error_reports` / `failed_jobs`: Ruby vs Rust backtraces, hostname, pid
  and `locked_by` for the seed's Kaltura MediaObject job, and the
  LocalStorage ENOENT for "Uploaded Media/Clip". Both servers raise the same
  error with the same message.

### G4

The mutant wrote `<allowed_extensions/>` instead of
`<allowed_extensions></allowed_extensions>` in `cc_assignment.rs`. The
export scenario went from 3 failures to 6, with package DIFFs on three
assignment XML files. The source was reverted, and the clean binary was
restored and used for every measurement above.

## What changed

Exporter (`rust/crates/web/src/cartridge/`):

- `bx.rs` ports Builder::XmlMarkup: `& < >` escaping for text, plus `"`,
  `&#10;` and `&#13;` in attributes. A nil attribute prints `""`. A nil tag
  is `<x/>`, an empty string is `<x></x>`, and attributes keep insertion
  order.
- New Builder writers port Rails' writers byte for byte:
  - `cc_course.rs`: course_settings and context.xml.
  - `cc_assignment.rs`: assignment settings and noop overrides.
  - `cc_topic.rs`: topic XML.
  - `cc_qti.rs`: the QtiGenerator, including assessment_meta and banks.
- `export.rs`:
  - Rails association orders. Topics have Rails tie behavior, and folder
    contents use heap order (`ctid`).
  - Global `create_key` keys.
  - files_meta, usage rights, and lom metadata.
  - webcontent resources for every file.
  - lti_resource_links (imsbasiclti v1p3) and full BLTI tool XML.
  - media_tracks.xml and blueprint.xml.
  - Syllabus and organization `<item>`s.
  - Directory entries and ZIP64 extra fields that match rubyzip.
  - Selective exports record added items in `selected_content`, as
    `add_item_to_export` does.
- `links.rs` runs the `UserContent` HTML pass, adding lazy loading and
  re-serializing, before the link rewrite.
- `process_copy_params` globalizes keys on the current shard.
- The jobs process gets UTC account zones and the test `canvas_domain` in
  test mode.

Course copy and CC import (`importer.rs`):

- Each referenced file's `export_id` is stored in discovery order.
- Quiz conversion is skipped when no QTI converter is installed
  (`Qti.qti_enabled?`).
- allowed_extensions is a YAML Array, and an empty one is stored as NULL.
- `sanitize_field` cleans the HTML of pages, topics, assignments, quizzes,
  events and the syllabus.
- Grading standard data is upgraded to version 2 and stored as YAML.
  `usage_count` follows the assignment's `update_grading_standard`.
- Assignment groups get `default_assignment_name` from `name.singularize`.
- The wiki title is "<course> Wiki".
- Feeds, events, rubrics, topics and pages are saved with no user.
- External feeds and calendar events get the `infer_defaults` values.
- Rubric data is a HWIA with string keys in converter order. The course
  bookmark association is created with purpose `unknown`, and
  `association_count` / `read_only` are kept up to date.
- Modules:
  - prerequisites and completion_requirements default to `[]`.
  - prerequisites are ordered `type, name, id`.
  - `require_sequential_progress` is assigned only when the key is present.
- Announcements are imported before topics.
- Two topics on one assignment share it by migration_id.
- A topic with a blank message gets nil, and a topic with an assignment
  gets `old_assignment_id`.
- Imported topics get no default `posted_at`.
- Assignments get `all_day` / `all_day_date` from `infer_all_day`.
- Module item content gets `could_be_locked`.
- The course gets its global lti_context_id at import start, and
  `syllabus_updated_at` when the syllabus changes.
- Course settings keys are written in `clonable_attributes` order.

## What's left

These importer gaps are shared by course copy and CC import (the 25
remaining copy DB diffs):

1. **Course files**: `copy_attachments_from_course` / the file import.
   Gaps:
   - cloned_items, plus `cloned_item_id` and creation order on folders.
   - The hidden "Uploaded Media" folder.
   - Attachment row order and fields.
   - attachment_associations, media_tracks and thumbnails.
   - File ids and the `verifier` param in imported HTML links.
2. **External tools**: Rust doesn't port the `ContextExternalTool` save.
   Gaps:
   - `create_tool_settings` and `set_extension_setting`, which give an
     HWIA with `vendor_extensions` and `custom_fields`.
   - identity_hash.
   - `context_external_tool_placements`.
   - The tool content tags on external-tool assignments, which Rails
     creates with tag_type `default` and title "No title".
3. **Outcomes**:
   - `learning_outcomes.data` key style.
   - The `learning_outcome_groups` root title and root id.
   - Outcome alignment content tags for rubrics and assignments, which
     also shift module item ids and completion requirement ids.
4. **Topic side effects**:
   - discussion_topic_materialized_views.
   - The participant for the second graded topic.
   - stream_items and stream_item_instances.
5. Smaller tables:
   - versions for the Rubric and the topic's assignment updates.
   - post_policies ids and the course policy `updated_at`.
   - The `refresh_content_participation_counts` progress.
   - auditor_course_records.
   - CC import migration_issues.
   - The `assignment_groups` keys in the copy's migration_settings, and
     `asset_map_attachment_id`.
   - Rails touching the source course's updated_at during a copy.
6. The explained diffs:
   - assignments.lti_context_id is a random UUID on both servers.
   - The export zip md5, error_reports and failed_jobs, as above.
