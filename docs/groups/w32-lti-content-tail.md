# w32 lti-content-tail

Slot 10, Opus. Finishes the w31 shard-lti-content two-server gate.
Harness: `/scratch/wave32/lti-content-tail/` (the w31 one, containers
`w32-lti-content-tail-*` on an `--internal` network, no outside sends).
Gate: `two_server_w31.py`, scenarios `devkeys`, `lti13`, `lti11`,
`content`. Each case compares Rails and Rust from the same DB snapshot:
status, body, DB rows on both shards, and side effects.

## Result

| Gate | Before | After |
|---|---|---|
| devkeys (17 cases, 2 new) | 0 | 0 |
| lti13 | 1 | 1 (Rails quirk, below) |
| lti11 (`lti_context_id` unhidden) | 0 | 0 |
| content | 32 | 11 (all Rails' own failure or pre-existing exporter gaps, below) |
| G4: `retarget_to_record_shard` made a no-op | - | content 11 -> 21 |
| w29 shards-tail set (6 scenarios) | PASS | PASS (all 6) |
| pass-4 domains + enrollments | 0 | 0 |

## Landed

| SHA | What |
|---|---|
| 2a91c17c6ae | Cross-shard content jobs, LTI template binding |

## Fixes

**Jobs on another shard's record.** In Rails' test mode the request's
`Shard.current` stays the default shard, so jobs are queued there and
name their record by global id. `ContentExport#export` and
`CourseCopyWorker#perform` then `shard.activate` the record's shard. The
Rust worker looked the record up on the job's shard, missed it, and
dropped the job. `Call::retarget_to_record_shard` now rewrites those two
calls to the record's local id and the worker runs them on its shard.

**Source course lookup.** After the rebase, `perform_course_copy_worker`'s
new `Course.find` read the global id on the job's shard and failed every
cross-shard copy (content 11 -> 26); it now reads on the course's shard.

**Course copy across shards.** The copy's export is created and run on the
source course's shard, its settings are a `HashWithIndifferentAccess`
(with `selected_content.attachments` after the export, as Rails), and the
worker reads its state on that shard. Rails then fails the copy: the
attachment path is built from the global id, which isn't on disk, so it
records `Error identifying package type: No such file or directory @
rb_sysopen - <path>` as a warning issue. Rust builds the same path and
fails the same way (brief: match, don't fix). Progress in an
`import_immediately` conversion is scaled by 0.5, as Rails does.

**Progress and ids.** `ContentExport#initialize_job_progress` creates the
progress on `Shard.current` (the default shard), so the export's
association never finds it again; the create response shows the
in-memory one. Rust does the same: it creates the progress on the default
shard and filters `find_progress_by_contexts` to the owner's shard.
Content migration `id_prepender` uses the local id, and `progress_url`,
module item urls and `Link` headers use `to_param` ids.

**Blueprint flag.** `is_master_course?` runs `where(course_id:)` on
`Shard.current`, so a remote course answers `blueprint: false`. The
blueprints query is now limited to default-shard ids. The syllabus
template setting is stored as a string, as `add_setting` does.

**Export attachments.** Their root account and namespace come from
`Attachment.current_root_account`, which a job sets to `job.account`
(`Account.default`). On a non-default shard `file_namespace` is the global
asset string (`account_10000000000001`). The exporter also creates the
course's `Uploaded Media` folder (or root folder for a copy), touching
the course, like `CC::WebResources`. `Folder.unique_folder` leaves
`locked` NULL, as `create!` does.

**LTI key through an inherited template.** Binding a developer key whose
registration lives on a parent account ran the API-key path. It now runs
`bind_inherited_lti_key`: it installs the template registration in the
binding account (a local copy, its tool, and bindings), then answers 201
or 200. `web-accounts` calls `web-lti`'s installer through the
`INSTALL_TEMPLATE` hook in `web-core`, since neither crate depends on the
other.

**LTI 1.1 opaque ids.** With `lti_context_id` unhidden, lti11 passed on
the old binary too. `Lti::V1p1::Asset` returns the stored id for an
existing record (`context_id_for` only fills new ones), and Rust already
did the same. No change.

## Rails quirks left in the gate

- lti13 `asset_user_accesses.display_name`: Rails writes the tool name on
  this access; Rust leaves it NULL. Left alone per the brief.
- content, blueprint sync (cases 16 and 21, and `content_exports`,
  `attachments`, `error_reports`, `failed_jobs`, `remote_error_reports`,
  `remote_master_courses_master_content_tags`,
  `remote_master_courses_master_migrations`): Rails'
  `MasterMigration#perform_exports` doesn't activate the migration's
  shard. It builds the master export on the default shard (where the LTI
  links `union` raises "multiple shard values passed to union", an
  error report), then `generate_imports` inserts the child content
  migration on the default shard with the remote subscription's global id
  and hits `fk_rails_04f446621a`. The migration ends `exports_failed`
  with three error reports and a failed job. Rust finds no master
  migration on the job's shard and drops the job, so it stays `queued`.
  Both outcomes come from the test-mode job shard. Matching Rails would
  mean porting the default-shard export of a remote course, the FK
  error's Ruby message, `fail_export_with_error!`'s error report, and
  the permanent-failure callback, all for a path that only exists in
  test mode. Not done.
- content case 15 and `remote_attachments` size/md5: the Rust CC exporter
  differs from Rails' in content the single-shard gates don't cover
  (course settings defaults, `blueprint.xml`, `media_tracks.xml`,
  `context.xml` fields). This was there before this wave.

## Harness changes

- devkeys: two cases that bind and unbind key 2 through the inherited
  template.
- lti11: no longer seeds `lti_context_id`; it is compared in bodies and
  rows.
- The Rails drain runs each job under `Delayed::Worker.running_job`, so
  `job_ids` are recorded as with a real worker.
- The jobs container mounts the slot's `file_store.yml`.
- The versions/stream_items uuid normalizer also strips the quotes Psych
  puts on a uuid that starts like an invalid octal (`'018d…'`). Each
  server makes its own random submission `lti_id`, so this was a random
  flake.

## Left

- The blueprint `perform_exports` quirk and the CC exporter content gaps
  above.
