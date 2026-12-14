# Wave 24: files, round 2

Area: `routes/files*`, `routes/migrations*`, `file_store.rs`. Slot 13.
Round 1 (`w24-files.md`) stopped at 122 `Fallback(` sites.

## Counts

| Path | Before | After |
|---|---|---|
| routes/files.rs + routes/files/ | 97 | 73 |
| routes/migrations* | 6 | 0 |
| file_store.rs | 19 | 14 |
| Total | 122 | 87 |

Net: 35 sites ported. No site was split.

## Commits

- 6bea1552a8c: files, migrations: port 35 more Rails fallbacks.
- This report and the gate scripts (`rust/scripts/w24-files2/`).

## What was ported

- files#show HTML:
  - Flash files, study assist, and module prerequisite locks evaluated per course.
  - Another user's files and a merged user's files, including logged-out viewers.
  - `CONTEXT_TIMEZONE` for a User context.
- files#index and users#files:
  - `only_contexts` (Rails drops trailing empty fields).
  - Stale enrollment states, saved as Rails' `ensure_current_state` saves them.
  - `require_assignment_groups`.
  - Another user's files page.
- Assessment question files:
  - The 401 page, with the cookie-consent script.
  - `reorder`, `update`, and `show_relative` raise the NoMethodError for `folders`.
  - An update of another file is a 404 in the question's context.
- Uploads:
  - `create_success` callbacks.
  - URL uploads with a missing context (RecordInvalid).
  - Group `submit_assignment` uploads into the submissions folder.
  - An empty file name saves the row, then raises `tr` for nil.
  - The namespace is always the domain root account's.
  - User folders get root account 0.
- `icon_metadata` with non-object JSON.
- Lock explanations: a render error is a Rust-bug 500, not a fallback.
- Migrations:
  - Attachment JSON in exports and master courses.
  - A `selective_data` overview that isn't a hash.
  - Attachments with no `path_name`, sorted with Ruby's msort.
  - `?type=submodules_*` when `context_modules` isn't an array: Rails' `detect` raise.
  - The index creates the root folder through the shared `get_or_create_root_folder`, not a local copy. Like Rails, it leaves `locked` and `position` unset and touches the course.

## Shared pieces

- policy:
  - `User.active_merged_into` is loaded with a recursive CTE.
  - `check_accounts` follows it, as Rails' `active_merged_into_user` does.
- `page/error_pages.rs`:
  - AssessmentQuestion arms in `context_layout` and `render_unauthorized`.
  - An XHR raised inside an action logs format `:js`. `fix_xhr_requests` runs before every controller filter.
- `page/layout.rs`: `context_features [false,false]` only for a User `current_context`.
  - Every other `user_current_context` caller passes a User.
- `api/error_report.rs`:
  - Path parameters for routes ending in `*glob`.
  - `.txt` paths log the text format.
- `api/raised.rs`: `implicit_name` (the Ruby class word in "no implicit conversion of X").
- `after_write.rs`: `note_preflight_context` (the `as=` meta header).
- `groups_collab/pages.rs`: `CONTEXT_TIMEZONE` on another user's 401 page.

## Gates

- Gate 1 (`rust/scripts/w24-files2/run.sh`, slot 13, `REQUIRE_RUST=1`):
  - show 47/50, aq 33/35, misc 35/37, mig 103/105. Every case was served by Rust.
  - The remaining diffs are noise:
    - A random `jti` in the Flash file token.
    - `context_module_progressions.updated_at` written from the real clock.
    - Request ids the diff didn't mask.
    - The random `quota_exemption` hash in group upload URLs.
- Gate 2: 14 check-suite files, 670 examples.
  - Files: files, folders, content_exports, content_migrations, master_templates, migrations_issues, and usage_rights APIs; selenium files, files_v2, content_migrations, and groups_pages_student.
  - Result: 0 failures in both external and rust modes.
- Gate 4: `'detect'` changed to `'detekt'` in the submodules raise. Gate 1 mig then differs on all 6 hash-overview `submodules_` cases.
- Write-safety: no new flags. All 77 are also at HEAD.

## Left (87)

- External services the test stack doesn't run:
  - Kaltura: media_objects, media_tracks, media_player, services_api, rce_config.
  - Canvadocs (canvadoc_session).
  - Bedrock (smart_search).
  - The safer files domain and its verifiers (safe_domain, file_session).
  - InstFS-hosted files (thumbnails, downloads, file_preview).
- file_store.rs (14):
  - Non-local storage.
  - Malformed multipart uploads, and non-multipart files_api uploads. Rails' behavior is measured:
    - A blank file is a 400.
    - A string file raises NoMethodError `rewind`.
    - A string attachment raises TypeError (Symbol into Integer).
    - Porting it needs `run_parsed` restructured.
  - A local write error.
  - `create_success` for content migrations or SIS batches whose rows are missing (owners: migrations, sis_jobs).
  - Instfs downloads.
  - An attachment with no filename, or one missing on disk.
- files#show:
  - No context (ctx_files, show_html).
  - Bare HTML outside the viewer's files.
  - A deleted file in another user's files or in a question.
  - The question show page.
- file_preview: tokens and `sf_verifier`, a login without a pseudonym, module locks, and a 404 in another user's files.
- folders#create `source_folder_id` (a folder clone; 2 sites).
- Bookmarked pagination with a missing anchor (2).
- Destroy with `replace=true` in another context (2).
- `create_pending` without a context.
- Download in a merged user's files.
- The locked download HTML render.
- The reorder error page in another user's files.
- `files#update` with `uploaded_data`.
- Attachment association verifier (outside the root account, context access).
- Account files non-HTML format.
- An unported attachment `context_type`.
- `files api_show` inst_access JWT (owner: auth).
