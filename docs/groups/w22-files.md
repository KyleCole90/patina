# w22 files (slot 13)

Area: `rust/crates/web/src/routes/files*`, `routes/migrations*`, `web/src/file_store*`.

The cp21 runs had no check-suite proxied hits and no unregistered routes in this area. `media_download.mp4` belongs to `users`; see w21. So this wave worked on step 3: `Fallback(` sites grouped by shared cause.

## What changed

| Commit | What |
|---|---|
| `0b3b4cd796e` | Shared `error_pages`: `render_404_message_with` renders an action's `@not_found_message`, and the action's own bundles now come before the view's `not_found_index` bundle. |
| `5fc8f22e239` | Files area port (details below). |

Details of the files area commit:

- **`file_preview`:** the whole action renders in Rust, including logged-out viewers:
  - `no_preview`, the 401 `unauthorized_preview` page, and `lock_explanation` (folder, `unlock_at`, `lock_at` and `locked`);
  - the 404 page in the course or the viewer's user context.
- **`files#show` HTML:**
  - Deleted file, uploader: a flash redirect to the context's files page. Anyone else: the 404 page with "This file has been deleted".
  - The bare `/files/:id` route handles deleted files the same way.
  - A deleted file whose path now holds a live file shows the live file (`find_attachment_possibly_replaced`).
  - Processing files and media files (`media_preview` div) render in Rust.
  - Refusals return the 401 page in context.
- **`files#show` JSON:**
  - The uploader of a deleted file gets `{"deleted": true}`.
  - Processing and media files are answered in Rust.
  - When download is denied, the answer is `no_error_on_failure`'s 200 with the attachment's state.
- **`files#update` and `files#images`:** refusals now render the 401 page in Rust.
- **Media views without Kaltura** (`media_objects#show`, `iframe_media_player`, `media_object_inline`, `media_attachments_iframe`, `immersive_view`): Rails raises `NoMethodError` from `CanvasKaltura::ClientV3.new`. Rust answers with:
  - the 500 page and `ErrorReport`, for a media id missing from the DB and for logged-out viewers;
  - the login redirect for refusals.
- **Kaltura configured:** media views count Kaltura as configured only when `ClientV3.config` is set (an enabled `kaltura` plugin setting with `partner_id` and `subpartner_id`), as do `media_player` and `services_api`.
  - With a config, the thumbnail and redirect URLs are built in Rust.
  - A disabled or partner-less setting is answered as unconfigured.
- **`folders#update` JSON:** the root-name and recursion validation errors now answer in Rust.
- **`/users/:id/files` for a missing user:** answered with the 404 page.
- Removed dead code from `file_store.rs`: `valid_verifier`, `access_allowed` and `load_jwt_keys` had no callers.

Gates:

- **Gate 1** (`rust/scripts/w22-files/run.sh`, slot 13; HTTP plus full DB row diff, including logged-out and unauthorized cases): **55 of 55 identical**. Rust served 49; 6 are proxied by design.
- **Gate 2** (`external` vs `rust`): **0 Rust-only failures** across these spec files:
  - `services_api_spec`, `files_controller_api_spec` (38 vs 37), `media_objects_controller_api_spec`, `folders_controller_api_spec` (0 vs 0);
  - selenium: `files_show_spec`, `rce_caption_manager_spec`, `wiki_pages_media_spec`, `new_files_spec`, `files_v2/files_spec` (49 vs 1), `user_content_post_processing_spec`, `speedgrader_comments_spec`, `rce_next_spec`.
  - Two Rust-only failures passed when rerun alone: `new_files_spec.rb:178`, a drive.google.com CSP console error, and `rce_next_spec.rb:1357`.
  - The Rust log showed 3,192 `served="rust"` and 0 `served="proxy"`.
- **Gate 4:** the `PREVIEW_BOX` style mutated to `margin:1` gave 0 of 2 identical.
- **`write-safety/check.py`:** nothing in this area. Its 3 flags are in `bookmarks.rs` at base `e132e0b48a8`, which belongs to another area.

## Counts

- **`Fallback(` in area (base `e132e0b48a8` -> after):** **252 -> 226**
  - `media_objects` 30 -> 20, `file_store` 27 -> 21, `files.rs` 62 -> 59, `show_html` 16 -> 14, `w16_b2_more` 6 -> 4, `show_json` 7 -> 6, `media_player` 6 -> 5, `user_files_html` 5 -> 4.
  - `w16_b2_folders`, `services_api` and `media_tracks` are unchanged in count. The folders and services_api changes moved existing sites rather than removing them.
- **Proxied in cp21 runs:** 0 -> 0 in the check suite. Out of suite, `media_download.mp4` stays with `users`.

## Left, and whose it is

- **Kaltura with a config** (`media_objects`, `media_tracks`, `media_player`, `services_api` startSession, `rce_config`, `immersive_view` sources): these are HTTP calls to Kaltura, so Rails keeps them.
- **Media track writes by media object without `exclude[]=sources`:**
  - Rails writes the track, then raises from `media_sources`.
  - After a write, Rust can only answer with `after_write::respond`, which gives plain-text "Internal Server Error" on non-API routes instead of Rails' 500 page. So these stay proxied.
  - Owner: shared `after_write`. It needs to render `error_pages::raised_page` without the chance of forwarding.
- **`viewed!` delayed job on media views:** not ported. The views that call it are the ones still proxied when Kaltura is configured.
- **`check_attachment_access` special params** (`sf_verifier`, `verifier`, `location`, JWT, `access_token`, InstFS) across `files.rs`, `safe_domain`, `file_session`, `show_*`, `media_*`: verifier and JWT verification is not ported yet.
- **Assessment-question contexts** (`ctx_files`): the 401 page and the 500 page in an `AssessmentQuestion` `@context` are not modeled by the shared error-page layouts.
- **`media_tracks` validation errors:**
  - `update!` raises `RecordInvalid` after `find_or_create_track` may already have written.
  - Rails' answer to that is not modeled.
- **`folders#update` HTML validation error:** `render :edit` has no template (`MissingTemplate`), and the HTML validation error stays proxied.
- **`folders#update`, other cases:** a name over 255 characters, and moving a root folder, also stay proxied.
- **`content_migrations`, `content_exports`, `epub_exports`, `master_courses`:** external tool selection, overview attachments on InstFS, and cross-root-account subscriptions. Unchanged since w21.
- **`smart_search`:** needs Bedrock outside test mode.
- **`asset_user_access_logs` plugin:** that plugin's writes.
