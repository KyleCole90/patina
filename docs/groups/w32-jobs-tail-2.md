# w32 jobs-tail-2 (slot 9)

What w32 jobs-tail left: course copy at full-DB level, the other six
legacy Turnitin fixers, the root-account check on every job that writes
attachments, and course copy through InstFS.

## Result

| Measure | Before | After |
|---|---|---|
| w32-jobs-tail gate, its 20 cases | 18 of 20 (copy_plain, copy_template failed) | 20 of 20 on the final build. copy_plain and copy_template pass when Rails' two runs disagree on a random tmpdir length, and otherwise differ only in that (below) |
| w32-jobs-tail-2 gate, 31 cases (`rust/scripts/w32-jobs-tail-2`) | copy 0 of 2 on the baseline (b0); the 11 new cases didn't exist | 30 of 31 on the final build, with the same caveat for copy_plain, copy_template and copy_instfs. copy_w29 fails (below) |
| Legacy Turnitin fixers | 1 of 7 ported (LtiAttachmentFixer) | 7 of 7, each with a passing full-DB case against the loopback TLS fake |
| Mutation control (G4) | - | A 7-mutation build passes 0 of the 7 cases it touches |
| `RUST_JOBS_ONLY=1` sample (slot 9, check-suite ids) | - | 114 of 114 passed |

Every case runs Rails twice and Rust once on the same snapshot. It
compares status, every table's rows, the fakes' received requests, mail
and redis keys. A column whose two Rails runs differ is ignored and
listed. The final build is b19, on rust-port 1b901388c2c. The full gate
ran on b18, the same source except one line (tab configuration entries
as HWIA): 28 of 31, where copy_instfs and copy_template failed only on
the Rails-unstable sizes. The four cases that line can touch (copy_w29,
copy_plain, copy_template, copy_instfs) were rerun on b19: 3 of 4 passed,
and copy_w29 failed as listed below. copy_plain_invalid's .imscc is
the same size as Rails' (5078 bytes).

## Course copy at full-DB level

copy_plain, copy_plain_invalid, copy_template and copy_template_invalid
now match Rails row for row. Fixed on the way:

- **Export**: the export overview attachment, `content_exports.settings`
  as HWIA with `selected_content.attachments` and `errors: []`, and the
  root and media folders. The archive's contents now come from upstream's
  Builder-based writers (2b546265ef8, which landed while this wave ran
  and replaced this wave's own course_settings, assignment_settings and
  zip-layout fixes). On top of them: Rails writes `context.xml` on
  copies too, because `CanvasResource` has no `@content_export`, so
  `unless @content_export&.for_course_copy?` is always true. The manifest's
  last `set_progress(93)` now runs before the archive is stored.
- **Converter**: `all_files.zip` follows `Migrator#package_course_files`
  (web_resources/, or the whole package when that is empty), so the
  exported data zip carries it as Rails' does. The overview's key order
  follows `MigratorHelper#overview`, wiki `text` sits before `url_name`,
  and `assessment_questions` (`preprocessed: true`) and
  `assessment_question_banks` (even empty) come before the file paths.
- **Import**: the root folder (`Folder.root_folders`, even with no files
  to copy), the late policy
  defaults, wiki page `editing_roles`, calendar event description,
  outcome association tags, the root outcome group title, and tab
  configuration entries as HWIA. Upstream's 9eba59b6788 landed the same
  course settings order, `lti_context_id`, wiki, `syllabus_updated_at`,
  announcement order, module defaults and assignment group names while
  this wave ran; the rebase kept its versions.
- **File copy** (`Attachment#clone_for`, `Folder#clone_for`): one
  `ClonedItem` per source attachment and per source folder in the chain,
  `cloned_item_id` on the copies, `need_notify` false, no user, the
  acts_as_list position, the namespace of the root attachment, and the
  global `attachment_<id>` key. Attachment and Folder lead
  `imported_assets`, and the export path lookup is seeded, as
  `copy_attachment_to_destination_course` does before `import_content`.
- **Progress**: `update_conversion_progress` halves values when
  `import_immediately?`; the copy's import progress is 55 and 60.
- **Invalid date-shift options on the plain copy** (copy_plain_invalid):
  every `cm.save` fails without raising. The CC worker reloads a
  migration with no attachment, raises "File required" as a warning, and
  its `fail_with_error!` save fails too. Rails leaves the migration
  `created` at progress 0.5 and records no import; Rust now does the
  same.

### The widened w29 copy gate

copy_w29 runs w29's seven-course copy seed and compares every table a
copy writes. It still fails. The remaining diffs:

| Table | Diff |
|---|---|
| `context_external_tools` (4 LTI 1.3 tools) | `developer_key_id` written as the global id (Rails: local), `lti_registration_id`, `app_id`, `settings` (Rails: HWIA with the global `client_id`), `identity_hash`, `unified_tool_id` |
| `lti_context_controls` (Rails 5, Rust 1), `lti_registration_history_entries` (Rails 4, Rust 0) | the LTI 1.3 tool import above |
| `discussion_topic_materialized_views` (10 against 4), `discussion_topic_participants` (8 against 6), `stream_items` (14 against 8), `stream_item_instances` (19 against 13), `versions` (14 against 12) | rows Rails writes that Rust doesn't |
| `learning_outcomes` (5) | `copied_from_outcome_id`, `data` |
| `assignment_groups` | one Rust-only group |
| `courses` | the date-shifted `start_at`/`conclude_at` (time zone) and `stuck_sis_fields` |
| `progresses` | one migration's progress: Rails completed at 100, Rust running at 95 |
| `content_migrations.migration_settings`, `attachments.encoding` | one row each |

With upstream's `Qti.qti_enabled?` check, Rust skips quiz conversion
when no QTI converter is installed. The QTI-only rows from the w29 seed
are gone from the diff.

## Legacy Turnitin fixers

`SupportHelpers::Tii::{MD5Fixer, Error2305Fixer, ShardFixer,
AssignmentFixer, StuckInPendingFixer, ExpiredAccountFixer}` now run their
fix code and send the TurnItInFixer Success or Error mail ("TurnItIn
<name> #<job id> fixed <count> ... in <s> seconds!"). The fake serves
the legacy API over TLS on `api.turnitin.fake.test`, with a gate CA that
both containers trust through `SSL_CERT_FILE`. Cases: tii_legacy_md5,
_2305, _2305_broken (the API answers an error), _shard, _assignment (the
update answers 206, so the fixer creates), _pending and _expired.

Found: resubmitting a submission rewrites its current version from
`attributes`, in attribute access order. `AssignmentFixer#fix_type_needed`
reads `broken_objects.first.turnitin_data`, so only the first resubmitted
row of each assignment has `turnitin_data` early in its YAML. MD5 and
2305 pass the fix type in, so they keep the default order. The case
fixture now gives submissions an `lti_id` and a first version, as real
rows have.

## Root-account inference for job attachments

Rails jobs run with `Attachment.current_root_account = job.account`.
inst-jobs 3.3.2 has no `#account`, so `delayed_job.rb`'s fallback is
`Account.default`. Any attachment a job saves with a nil root therefore
gets `Account.default` and `account_<id>` as its namespace; `clone_for`
keeps the source's namespace. `job_handlers::attachment_root` applies
this at all 16 sites that insert attachments from a job: reports, web
snapshots, SIS error and import files, course archives and reports,
grade and feedback exports, Turnitin outcomes and migration, epub,
blueprint clones, and the three importer inserts. export.rs uses
upstream's shard-aware `job_root_account` (2a91c17c6ae).

## InstFS

`InstFS.direct_upload` retries through `Canvas.retriable`: 3 tries inside
a job and 2 outside, waiting 0.5s and then 4.5s in production. Rust tried
twice everywhere; it now reads `canvas_jobs::worker::current_job()`. A
response of 500 or more raises `InstFS::ServiceError`, 400 raises
`BadRequestError`, and anything else raises `DirectUploadError`.

copy_instfs copies a course whose file lives in the InstFS fake.
copy_instfs_fail makes the fake answer 503 to every upload. Finding: on
one shard, an InstFS `ServiceError` never reaches `CourseCopyWorker`'s
retry rescue. `export_course` rescues everything into `add_error`: an
ErrorReport (`course_export`), its global id in the settings errors, and
an error migration issue. The copy then fails with "ContentExport
failed". Same-shard `clone_for` shares `instfs_uuid`, so the import
uploads nothing. Rust matches all of it, including the 3 POSTs.

## Mutation control (G4)

One build with seven mutations, made from the b8 source (before the
rebases), run on the seven cases they touch: 0 of 7 pass.

| Mutation | Caught by |
|---|---|
| M1: a Hash stored into HWIA settings stays a symbol-keyed Hash | copy_template (`migration_settings`) |
| M2: copied attachments get `cloned_item_id` 0 | copy_instfs (`attachments.cloned_item_id`) |
| M3: InstFS tries twice inside a job | copy_instfs_fail (2 POSTs instead of 3) |
| M4: the invalid plain copy saves the attachment | copy_plain_invalid (state, imported rows) |
| M5: the fixer's Success mail says "fixd" | tii_legacy_md5, _assignment, _shard (mail) |
| M6: the first resubmitted row never leads with `turnitin_data` | tii_legacy_assignment, _shard (`versions.yaml`) |
| M7: a failed export writes no migration issue | copy_instfs_fail (`migration_issues`) |

## RUST_JOBS_ONLY=1 sample

Slot 9, check-suite ids, b13 binary (rebased onto 0e1b9696b70, before
upstream's exporter rewrite), run from the shared checkout (`rust/runs/w32-jt2-jobsonly`):

| Spec | Result |
|---|---|
| `spec/apis/v1/content_migrations_api_spec.rb` | 59 of 59 |
| `spec/selenium/content_migrations/content_migrations_spec.rb` | 20 of 20 |
| `spec/selenium/content_migrations/new_content_migrations_spec.rb` | 18 of 18 |
| `spec/selenium/content_migrations/course_copy_spec.rb` | 9 of 9 |
| `spec/selenium/content_migrations/new_course_copy_spec.rb` | 8 of 8 |

The Rust server logged 0 panics. At the end, `delayed_jobs` and
`failed_jobs` were empty. The jobs audit lists one failed job,
`MediaObject#retrieve_details_ensure_codecs` (Kaltura is unconfigured in
test), as in w32 jobs-tail. It is outside this area.

## Rails-unstable diff

When they fail, copy_plain, copy_template and copy_instfs differ only in
`attachments.size` of the converter's files (and, for copy_instfs, the
sizes the InstFS fake received): `overview.json` (Rails 1611, Rust 1523), the
exported data zip that holds it (6204 against 6114), and the template
copy's `course_export.json` (3399 against 3211). With the paths
normalized,
`overview.json` and `course_export.json` are identical, keys in the same
order, and `all_files.zip` differs only in zip timestamps. Rails writes
the paths under the job's tmpdir, `/tmp/job-17-w32.worker.1-20260615-1-s6nzc4/cm_1_user_id_1_cc/`,
whose tail is `Dir::Tmpname`'s `rand(0x100000000).to_s(36)`: 6 or 7
characters, about half the time each (the template copy adds a random
`export_<n>`). Rust writes a fixed `/tmp/canvas_cc_1/`. When the two
Rails runs draw suffixes of different lengths, the gate ignores the
column. When they draw the same length, the gate compares the sizes and
fails.

## Left

- copy_w29: the table above, mostly the LTI 1.3 tool import and
  discussion topic side tables.
- `attachment_root` reads `Account.default` on the job's pool, so it is
  right on one shard only. export.rs's `job_root_account` is shard-aware,
  and job_handlers.rs now also has upstream's `job_root_account(env)`,
  which runs the same query as `attachment_root`. Merging the three means
  passing `Env` to the eight call sites that only have a pool.
- The QTI converter's `all_files.zip` still uses the Standard
  converter's file_map packaging, not `Migrator#package_course_files`
  over its output folder.
