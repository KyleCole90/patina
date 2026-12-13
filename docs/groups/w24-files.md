# Wave 24: files, migrations, file store

Area: `routes/files*`, `routes/migrations*`, `web/src/file_store.rs`.

`Fallback(` sites: 164 at cp23 (files 122, migrations 23,
file_store 19) to 122 (files 97, migrations 6, file_store 19).

## What changed

SHAs: 5b7b242a4a6 (ports); the folder no-op update lands with this doc.

- Migrations: ids use `api::find` (`find`, `where(id:)`, SIS ids for
  courses, accounts, groups and users), so the local id parsers and
  their fallbacks are gone. Epub and web zip exports answer their
  feature-off cases (500 missing template for epub's JSON branch;
  the HTML `404_message`, even on the API, for web zip's bare
  `render template:`). The import page's `QUESTION_BANKS` keep numeric
  ids. `migration_selection` tools sort by ICU collation, use the
  locale's labels, and honor `lti_registrations_next` LTI 1.3 rules,
  in course and group contexts. Content migration update raises
  (nil or unknown type) and `selective_data` overview errors render
  Rails' 500 page. Blueprint cross-root-account children answer the
  422. New Quizzes export retries reuse the failed assignment's group
  and position.
- Folders: `folder` param raises (nil, scalar, list) render before
  `respond_to` with no context; `folder_id` create skips activity;
  user folders take root account 0; renaming a root folder keeps
  Rails' quirk (JSON shows the root as its own parent, the row keeps
  nil); an update that changes nothing writes nothing; folder destroy
  sets `modified_at`.
- Files: file update enqueues `infer_encoding` and touches the
  context; destroy touches the context and records activity only for
  the HTML answer; destroy with `replace` raises (missing file on
  disk, no filename) in the file's context before any write;
  `create_pending` param raises; the broken-link page (400) and its
  401 match Rails; deleted-file downloads answer JSON
  (`{deleted: true}`); `GET /groups/:id/files/:id` gets a route
  (inline, JSON, download, preview in Rust; the HTML page forwards as
  "files#show HTML in a group").
- `page/error_pages.rs`: an API `404_message` renders the HTML page
  instead of proxying; a raised page keeps the noted tab.
- Gate harness: `w22-files/gate1.py` restores `FILES_DIR` (in the Rails
  container) before each side, like the DB.
- `db/src/calendar_rows.rs` (calendar's): the limited-access account
  query reads `Enrollment.active` as every state but deleted, as Rails
  does; files#show used it and failed a files API example without it.

## Gates

- Gate 1 (`rust/scripts/w24-files/run.sh`, cases folders, files_web,
  misc, migrations, epub): all identical and Rust-served except two
  kept fallbacks ("create_file without a file name": Rails saves the
  row, then raises on `tr` for nil; "files download in a merged
  user's files").
- Gate 2: 15 check-suite files, 641 examples. External: 0 failures.
  Rust: 1 failure (limited access, fixed
  above); the files and folders API files then passed 144 and 132.
- Gate 4: mutating the blueprint cross-root message makes
  "blueprint add cross root" differ (the case uses a sub-account
  blueprint; a root account's `associated_courses` can't hold a
  cross-root course).

## Left (122)

- Kaltura, instfs, Canvadocs, Bedrock, and the safer files domain
  outside test mode: external services the test stack doesn't run
  (media_objects, media_tracks, media_player, services_api,
  canvadoc_session, smart_search, safe_domain, file_session).
- file_store.rs (19): non-local storage, upload via URL, malformed or
  non-multipart uploads, and `create_success` callbacks for avatars,
  content migrations and SIS batches (owners: users, migrations,
  sis_jobs).
- files#show HTML corners: another user's files, inline content,
  study_assist, module prerequisite locks, assessment-question
  contexts.
- files#index: group context, `only_contexts`, stale enrollment state;
  users#files for another user.
- Serializer `Unported` maps (4 in migrations).
- `selective_data` overview JSON that isn't an object, and attachments
  with no `path_name`.
