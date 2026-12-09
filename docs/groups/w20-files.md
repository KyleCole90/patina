# w20 files (slot 13)

Area: `routes/files`, `routes/migrations`, the respondus QTI import, and
attachment store writes.

## What changed

| Commit | What |
|---|---|
| adb6d710184 | modules: `create_progression_if_missing` writes the database's `NOW()` like `create_and_ignore_on_duplicate` (it wrote the request clock). The modules owner was told in the LOG. |
| 628cc9488c1 | migrations: the `queue_migration` requeue job is delayed from the migration (`sender_is_class: true`); `yval_to_ruby` keeps nested HWIA; `queue_content_migration_at` (pool and clock, no `Call`) |
| 9e8b18c2391 | `files_store`: `assert_folder_path_hidden` (the `assert_path` block's `hidden`), Folder `after_save :touch_context`, `locked` left NULL |
| "files: locked files, error pages, small routes" | files area: locked-file page, error pages, small routes (below) |
| "respondus: QTI imports in Rust" | respondus QTI imports in Rust |
| "scripts: w20 files gate 1" | `rust/scripts/w20-files` gate 1 |

The files area commit contains:

- **files#show locked (403).** Manual, `unlock_at`, `lock_at`, folder, and unpublished or future module locks, with Rails' `lock_explanation` in the user's zone. A module with prerequisites or sequential progress still goes to Rails.
- **Error pages that fell back now render Rails' page.** These are the media controllers' `render_unauthorized_action` (no `@context`, `no-cache`), media track and bare `/files/:id` RecordNotFound, download, `inline_view`, `folders#show`, and `files#reorder`.
- **New `ErrorAt` fields.**
  - `robots_noindex`: files#show sets `X-Robots-Tag` before anything raises.
  - `student_view`: `STUDENT_VIEW_PAGES["files#show"]` has no tab check.
  - A User `@context` layout gives the viewer as `/files/:id`'s context, with `current_context` and `context_asset_string`.
- **Small routes.**
  - `content_imports` intro and index redirects (`cache_buster`).
  - `migration_issues` POST: ActionNotFound renders the router's 404 page without `SENTRY_BOOT_MESSAGE` (`chrome::action_not_found_route`).
  - `canvadoc_sessions#show`.
  - `/dashboard/comment_session`: Rails' NoMethodError 500, through `Fallback::raised`.
  - `react_files`: the course 401 and the redirect when the tab is disabled.
- **Two pre-existing mismatches fixed.** files#show's `<title>` keeps the `provide` block's `"  …\n"`, and its student view button no longer checks the files tab.

The respondus commit: `do_import`'s checks run with the reads. Its writes come after the login writes: the hidden folder, the migration, the `qti_import.zip` attachment with an `infer_encoding` job, and `export_content`. `write-safety/check.py` reports 0.

## Gates

- **Gate 1.** `rust/scripts/w20-files/run.sh`: 70 of 70 identical, 68 of them served by Rust.
  - Two JSON 404s outside an XHR stay in Rails ("404 page format").
  - Masked: Mime::Type `hash:` in ErrorReport data, the random `sf_verifier` jti, and `context_module_progressions` timestamps, which are the database's `NOW()` on both sides.
- **Respondus gate 1.** 100 to 101 of 103 identical, depending on the run. The leftovers are a heap-order `courses` list, as w19 ported on purpose, and `malformed`, proxied on both sides. Each passes alone.
  - Each import flow runs on a freshly restarted Rails: `Folder.assert_path` memoizes `@@path_lookups` per process.
  - quiz text, qdb and zip imports are identical, including folders, attachment, jobs, progress and settings YAML.
  - An OOXML-looking zip is proxied by design.
  - `flows.py` now resets Rails' caches after its seed.
- **Gate 2, both modes.** 16 check-suite files, 532 examples; all pass in both modes.
  - `files_v2/files_spec.rb` in rust mode first lost its Chrome context (43 failures, "no such frame"), then passed 54 of 54 on a rerun.
  - `respondus_endpoint_spec.rb`: the same 3 failures in both modes, as in w19 (in-process ContentMigration stubs).
  - All 28 respondus requests in the spec run were served by Rust; w19 left 3 proxied.
- **Gate 4.** `gate4.sh` mutation: drop the folder-lock check in `show_html`. Gate 1 then breaks only "show locked folder student" (3 of 4).
- **Unit and write-safety.** `table_tests` passes; `write-safety/check.py` reports 0.

## Counts

- `Fallback(` in the area: 394 → 391.
  - files: 285 → 276.
  - migrations: 46 → 46.
  - respondus: 63 → 69. The import's guards (replace, duplicate file, unknown upload type) are new sites, but the import itself is now served.
- Proxied in the area (cp19): files#show locked 4, QTI import 3, react_files 1. All are now served, except module-prerequisite locks.

## Left, and whose it is

- `media_download.mp4`: users area (`routes/users.rs`).
- `POST /courses/:id/start_offline_web_export`: courses (`routes/courses/fuc_tail.rs`).
- `submissions.json?zip=1`: submissions. `canvas_jobs::ruby::enqueue` is the shared enqueue port; ContentZipper needs its own job and a to-be-zipped Attachment.
- files#show locked by module prerequisites: needs progression evaluation for `locked_for?`.
- respondus: replace (`clear_for_replacement`), an upload whose MD5 matches a root attachment, and uploads libmagic might name otherwise.
- The remaining ~370 `Fallback(` sites in the area:
  - `file_preview` (~20), and files#show canvadocs, instfs and media.
  - content_shares (~12) and content_exports.
  - `file_session`, `create_pending`, `create_file`.
  - Bookmarked pagination anchors.
  - These were not reached because builds queued up to 2 hours for a slot this wave.
