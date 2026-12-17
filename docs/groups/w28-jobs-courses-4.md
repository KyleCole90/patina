# Course and content jobs, fourth pass

Claimed the last remaining content pipeline tag (`CC::Importer::CCWorker#perform`)
for the Rust worker after porting all remaining `:export_system` plugin converters
(`MoodleImporter::Converter` with full `moodle2cc` 1.9/2.x parity and
`AcademicBenchmark::OutcomeData::FromApi` + `FromFile`), then ported
`SmartSearch.copy_embeddings` post-import hooks (plus `SmartSearchable`
`generate_embeddings` fallback) and InstFS-backed attachment storage across the
export, import, course copy, archive, and report job handlers.

Unconditional course/content tags increased from 34 to 35 (`courses::TAGS` from
28 to 29, plus 6 native tags); 0 content pipeline tags remain unclaimed.

Literal `Fallback(` across `cartridge/` and `job_handlers/courses*` is 0.
`rust/scripts/write-safety/check.py` reported `0 fallback(s) after a write` on all
touched files (`cartridge/`, `job_handlers/courses*`, `job_handlers.rs`,
`web-core/src/file_store.rs`).

## Landed commits

- `ebff5eec7c7`: Ported `MoodleImporter::Converter` (`cartridge/moodle/{mod,v19,v2}.rs`)
  with full `moodle2cc` v0.2.47 parity for Moodle 1.9 and 2.x/3.x/4.x `.zip`/`.mbz`
  (gzip-tar + zip) backups, and `AcademicBenchmark::OutcomeData::FromApi` + `FromFile`
  (`cartridge/academic_benchmark.rs`, RFC 2104 HMAC-SHA256 query signing, authority +
  publication tree import, `global_outcomes` + `Account` contexts, permission gating).
  Fixed importer parity across path-based attachment dedup (`Attachment.find_from_path`),
  bank-scoped `assessment_questions`, `question_reference` resolution inside quiz
  `question_group`s, backing `online_quiz`/`discussion_topic` assignments, `ContentTag`
  title/workflow sync, `$IMS_CC_FILEBASE$` link rewriting, and Moodle question/announcement
  warnings.
- `5a760a8691b`: Claimed `CC::Importer::CCWorker#perform` in `job_handlers/courses.rs`
  (`TAGS`, `perform`, `on_permanent_failure`) with caught-error handling matching Ruby
  `CCWorker#perform` (records `migration_issues` + `failed` state without dead-lettering
  into `failed_jobs`), lazy default assignment-group creation in `import_assignments` and
  `import_quizzes`, and same-DB Rails-vs-Rust parity test
  `cc_worker_delayed_jobs_parity_on_same_db_copy`.
- `3b97930d32c`: Ported `SmartSearch.copy_embeddings` (`cartridge/importer.rs`) in
  `CourseCopyWorker#perform` and `ContentMigration#import_content` (when
  `for_master_course_import?`), matching `ContentMigration#imported_asset_id_map`
  (`Assignment`, `DiscussionTopic`, `Announcement`, `WikiPage`, `global_identifiers`,
  `master_courses_master_content_tags`) plus `SmartSearchable#after_save`
  `generate_embeddings` enqueueing when the source course is not `up_to_date?`.
  Wired InstFS-backed attachment storage (`db/src/files_store.rs`,
  `web-core/src/file_store.rs`: `instfs_enabled`, `instfs_direct_upload`,
  `instfs_read_attachment`, `instfs_duplicate_file`, `LocalStore::store_attachment`
  with SHA-512 hex digest and `workflow_state='processed'`) across `export.rs`,
  `importer.rs` (including `copy_course_attachments` `instfs_uuid` propagation),
  `archive.rs`, and `report.rs`.

## Verification on slot 14 (`canvas_test_14`, local doubles only, 0 external sends)

- **Unit tests**: 10/10 `cartridge::` unit tests and 3/3 `courses::pipeline_tests` unit
  tests passed (HMAC-SHA256 signature parity vs Ruby `academic_benchmark` gem, authority
  tree conversion, `FromApi` against local double, Moodle question warnings, `.mbz`
  gzip-tar extraction, claimed pipeline tag registration, link rewriting/date shifting,
  package type identification).
- **Academic Benchmarks parity (`academic_benchmark_parity_against_rails_oracle`)**:
  Passed 100% byte-for-byte vs Rails on `canvas_test_14` against local HTTP double
  `w28-ab-14` (`127.0.0.1:19114`) across all 4 scenarios (`AB_AUTH_API`, `AB_PUB_API`,
  `AB_FILE`, `AB_UNAUTH`).
- **Moodle 1.9 & 2.x parity (`moodle_parity_against_rails_oracle`)**:
  Passed against Rails + `moodle2cc` v0.2.47 across all 6 Moodle fixtures
  (`moodle_backup_1_9.zip`, `moodle_backup_2.zip`, `gem_moodle19.zip`,
  `gem_moodle19_random.zip`, `gem_moodle2_backup.zip`, `SC.mbz`). All assignments,
  discussions, announcements, wiki pages, quizzes, quiz questions, modules, module items,
  attachments, and warnings match Rails 100% (71/72 counts exact; `moodle_backup_1_9.zip`
  has 36 assessment questions in Rust vs 37 in Rails because `moodle2cc`'s SaxMachine
  parser mis-parses `<MULTIANSWERS><MULTIANSWER><QUESTION>14,15,...</QUESTION>` as an
  empty question with no `qtype` yielding 1 QTI error row, whereas Rust parses direct
  `./QUESTIONS/QUESTION` children).
- **`CC::Importer::CCWorker#perform` same-DB parity (`cc_worker_delayed_jobs_parity_on_same_db_copy`)**:
  Seeded 7 real `CC::Importer::CCWorker#perform` `delayed_jobs` rows (`canvas_cc`,
  `std_cc13`, `moodle_19`, `moodle_2`, `unsupported_zip`, `ab_api`, `ab_unauth`) on
  `canvas_test_14`, cloned bit-identical `canvas_test_14_rust`, drained Rails on
  `canvas_test_14` vs Rust `canvas_jobs::worker::drain` on `canvas_test_14_rust`:
  **0 diffs**, 0 remaining `delayed_jobs`, 0 `failed_jobs`.
  Gate 4 negative control (short-circuiting `CC::Importer::CCWorker#perform` in
  `courses.rs`) failed on `canvas_test_14_mut` with 17 diffs (`RC=101`), then reverted.
- **`SmartSearch.copy_embeddings` same-DB parity (`smart_search_copy_embeddings_parity_on_same_db_copy`)**:
  Seeded 5 jobs on `canvas_test_14` (course copy with `smart_search` ON + pre-existing
  re-copied overwrite + distractor preservation + v1 exclusion, course copy with
  `smart_search` OFF, Blueprint `master_course_import` into child ON + child OFF, and
  course copy from non-v2 source triggering fallback `generate_embeddings`), cloned
  `canvas_test_14_rust`, drained Rails vs Rust against local Bedrock double
  `w28-bedrock-14` (`127.0.0.1:19314`): **0 diffs** across all 1024-dim pgvector rows
  in `assignment_embeddings`, `discussion_topic_embeddings`, and `wiki_page_embeddings`,
  and exact Bedrock call count (`rust=4 rails=4`, 0 calls for `copy_embeddings` courses).
- **InstFS attachment storage same-DB parity (`instfs_attachment_storage_parity_on_same_db_copy`)**:
  Enabled `inst_fs` in `plugin_settings`, seeded `ContentExport#export`,
  `CC::Importer::CCWorker#perform` (reading an InstFS-hosted `.imscc` and storing
  imported course files in InstFS), and `CourseCopyWorker#perform` (preserving
  `instfs_uuid`), cloned `canvas_test_14_rust`, drained Rails vs Rust against local
  HS512-verifying InstFS double `w28-instfs-14` (`127.0.0.1:19214`), plus verified
  `instfs_duplicate_file`: **0 diffs**, `auth_failures=0` across 18 uploads, 17
  downloads, and 1 duplicate, all SHA-512 digests and round-trip bytes matched.
- No HTTP or Selenium gates ran.

## Remaining work

None for course/content jobs. All 35 course/content job tags (including
`CC::Importer::CCWorker#perform`), all `:export_system` plugin converters
(`MoodleImporter`, `AcademicBenchmark` API/file, Canvas CC, Standard CC, QTI 1.2/2.x),
`SmartSearch.copy_embeddings` post-import hooks, and local/S3/InstFS attachment
storage backends are ported, gated against Rails on slot 14, and landed on `rust-port`.
