# Course and content jobs, third pass

Transferred 4 broad content pipeline tags from Rails to the Rust worker:
`ContentExport#export`, `ContentMigration#import_content`,
`Canvas::Migration::Worker::CourseCopyWorker#perform`, and unconditional
`Canvas::Migration::Worker::QtiWorker#perform` (previously conditional on
`converter_absent()`). Unconditional course/content tags increased from 30 to 34
(`courses::TAGS` from 24 to 28, plus 6 native tags). `CC::Importer::CCWorker#perform`
remains unclaimed until its remaining plugin converters reach full Rails parity.

Literal `Fallback(` in this pass's Rust files is 0. `rust/scripts/write-safety/check.py`
reported `0 fallback(s) after a write`.

## Landed commits

- `5a4d9ae6f98`: Full AWS SigV4 S3 attachment storage (`put_bytes`, `get_bytes`,
  `copy_object`, `exists`/HEAD) in `canvas-web-core`, `LocalStore::read_attachment` /
  `write_attachment`, and `AttachmentFu#find_existing_attachment_for_md5` deduplication
  (`root_attachment_id`) in course archive and report handlers.
- `6ae4de75c27`: Full QTI 2.x and QTI 1.2 conversion (`cartridge/qti/{mod,html,item,test_conv,v12}.rs`):
  all QTI 2.x interaction types, scoring rules (`responseProcessing`), `modalFeedback`,
  `instructureMetadata`, flavors, lenient unclosed-XML recovery (`example/adaptive.xml`),
  `AssessmentTestConverter` quiz assembly, Respondus settings, and native QTI 1.2
  `<questestinterop>` conversion.
- `33d6770b87a`: Content export, conversion, and import pipeline
  (`cartridge/{links,export,convert,importer,pipeline_tests}.rs`) wiring
  `ContentExport#export` (all 8 export types, `waiting_for_external_tool`, `epub_exports`,
  `on_permanent_failure`), `ContentMigration#import_content` (Course, Account,
  `QuizzesNext` `migration_lti!`, Blueprint/Master Course deletions and
  `update_master_migration`, Course Template, selective import, date shifting, link
  resolution and `attachment_associations`, update-by-`migration_id`),
  `Canvas::Migration::Worker::CourseCopyWorker#perform`, and unconditional
  `Canvas::Migration::Worker::QtiWorker#perform`.

## Verification on slot 14 (`canvas_test_14`, local doubles only)

- **S3 attachment storage**: `aws_sigv4::tests::signs_like_the_sdk` and
  `file_store::s3::tests::put_get_head_and_copy_against_local_s3_double` passed (2/2).
  Live S3 parity (`archive_matches_rails` vs Rails against local SigV4 S3 double
  `w28-s3-14`) passed with exact DB, `root_attachment_id` MD5 dedup, and byte parity
  (98/98 total SigV4 PUT/GET/HEAD requests verified across all S3 runs with 0 signature
  errors). Local storage parity (`archive_matches_rails`) also passed.
- **QTI 2.x and 1.2**: 3/3 unit tests, `qti_items_match_rails` (5 Rails items), and
  `qti_full_parity_with_rails` passed with 0 diffs across all 20 QTI 2.x items,
  `QTI2_TEST` (`AssessmentTestConverter`), `qti_2_1.zip`, and `plain_qti.zip` (QTI 1.2
  compared against Rails with `QTIMigrationTool` installed locally in slot 14).
- **Content pipeline**:
  - Unit and route table checks (`pipeline_tests`, `cartridge::tests`, `cartridge::qti_tests`,
    `table_tests`) passed.
  - `content_export_matches_rails_oracle` passed against Rails on `canvas_test_14` for
    `common_cartridge`, `qti`, `zip`, `user_data`, `course_copy`, `course_template_copy`,
    and `waiting_for_external_tool` permanent failure.
  - `course_copy_worker_matches_rails_oracle` matched all 13 Rails resource counts,
    syllabus, rewritten assignment/file links, copied file bytes, idempotent re-copy
    update-by-`migration_id` (including `content_tags`), and `course_template_copy`.
    Negative control mutating the oracle `assignments` count failed as expected
    (`rust=1 rails=99`).
  - `import_content_selective_dateshift_blueprint_quizzes_next_and_account` and
    `qti_worker_enabled_imports_plain_qti_zip` passed on both local storage and live
    SigV4 S3 (`w28-s3-14`), verifying selective import, date shifting, `QuizzesNext`
    `migration_lti!`, Account `learning_outcomes`, Blueprint/Master Course deletions and
    `master_migration` completion, `plain_qti.zip` (1 quiz, 10 questions), and
    unsupported-package warning failure.
- No HTTP or Selenium gates ran.

## Remaining work

- `CC::Importer::CCWorker#perform` stays unclaimed until the remaining `:export_system`
  plugin converters it can dispatch to reach full Rails parity: `MoodleImporter::Converter`
  (full `moodle2cc` Ruby gem parity across Moodle 1.9/2.x backups) and
  `AcademicBenchmark::Converter` external API mode (`AcademicBenchmark::OutcomeData::FromApi`
  when `no_archive_file: true`). Canvas CC, Standard CC (1.0-1.3 + flat XML), QTI 1.2/2.x,
  basic Moodle 1.9/2.x, and AcademicBenchmark XML file converters are implemented and tested
  in `cartridge/convert.rs`.
- `SmartSearch.copy_embeddings` post-import hooks and InstFS-backed attachment storage remain
  outside the local/S3 storage scope.
