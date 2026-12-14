# Wave 25: files (slot 7)

Area: routes/files*, file_store.rs. Owner: wave 25 "files" worker (Opus medium).

## Counts

`Fallback(` sites in file_store.rs, routes/files.rs and routes/files/*.rs, counted as `[^:]Fallback(`:

- HEAD (cp24 tail): 87.
- After: 75. That is 17 sites removed and 5 narrower ones added (net -12).
- Proxied reasons hit by spec traffic: the only one ("files#show HTML with no context") is gone.

## Changes

- 05398339e80 `error pages: keep robots tag and files route defaults`. This touches shared code, in minimal and backward-compatible ways:
  - page/error_pages.rs: the raised 500 page honors `ErrorAt.robots_noindex`.
  - api/error_report.rs: `path_parameters` gain the files concern's `download`/`preview`/`inline` route defaults, which Rails lists first.
- 016b82841e4 `files: nil-context show and Kaltura media in Rust`:
  - files#show with `@context` nil now answers in Rust. This covers another user's files while logged out, bare `/files/:id` while logged out, and `/quizzes/quiz_submissions/:id/files/*`:
    - the `context_url(nil)` template raise (`page_exception`, no context);
    - the safe-files-domain redirect for inline content;
    - deleted files: the uploader's `url_context_class` raise with the flash notice, the 404 with the user's crumb under HTML, the blank.png preview, and JSON;
    - the inline/JSON preview without `log_asset_access`, which returns early on a nil context.
  - `kaltura.rs`: a port of `CanvasKaltura::ClientV3` covering session start, mediaGet, flavor assets, the playManifest and download URL, captionAsset, `media_sources` and `sort_source_list`, all inside `timeout_protection("kaltura")`. It is used by:
    - media_objects info/iframe;
    - media_attachments info/iframe/immersive_view;
    - `media_object_api_json` and `media_attachment_api_json` (sources, tracks, and link params only where Rails passes them);
    - index;
    - media_tracks create/destroy;
    - `start_kaltura_session`, `comment_session` and `include_upload_config`;
    - rce_config `kalturaSettings.hide_rte_button`.
  - `kaltura_config` reads the `partner_id`/`subpartner_id` presence from string keys only, like `res["partner_id"]`.
  - rce_config records `@context_enrollment` activity for its `course_id` query param.
  - The `/preview` route counts as `params[:preview]` in every context, including `disable_page_views` access logging and the deleted-image blank.png.
  - Media tracks whose content already says WEBVTT (or is blank) leave `webvtt_content` alone. The JSON reads `webvtt_content || content`.
  - account_files: an unknown format answers the 400 that Rails gives.
  - fuc_tail: the reorder error page in another user's files.
  - Gate scripts are in `rust/scripts/w25-files/`:
    - `fake_kaltura.py` runs as `fake-kaltura-7` on canvas-lms_default.
    - `seed_kaltura.rb` and `kaltura.py` are the Kaltura seed and cases.
    - `seed.rb` and `nocontext.py` are the no-context seed and cases.

## Gates

- Gate 1 (`rust/scripts/w25-files/run.sh`, `REQUIRE_RUST=1`):
  - nocontext: 81/82 match. The one diff is an unmasked quoted `request_id` in an error report, which is noise.
  - kaltura: 45/45 match.
- Gate 2: 6 check-suite files, 252 examples, 0 failures in both external and rust modes:
  - files_controller_api, quiz_submission_files, media_objects_controller_api, services_api;
  - selenium files_v2/files and files/new_files.
- Gate 4: the mutant mp4 content type `video/mpeg4` in kaltura.rs makes gate 1 differ on both `info e_ready` cases.
- Write-safety: no flags in the touched files. The nil-context template raise uses `after_write::page_exception`, because `ensure_media_object` can enqueue a job first.

## Left (75) and why

- External services that still need a fake and a port:
  - Canvadocs: canvadoc_session 4.
  - InstFS-hosted files: thumbnails, downloads, file_preview, safe_domain, and file_store 1369.
  - Bedrock: smart_search 2.
  - The safer files domain and its JWT verifiers: safe_domain 7, file_session 5.
  - S3/minio non-local storage: file_store 131.
- Kaltura remainders:
  - `MediaObject.create_if_id_exists` (a media view of an unknown id);
  - `create_asr`;
  - redirect under `authenticated_iframe_content`;
  - player/immersive pages requested as JSON. Rails' `render html:, layout: "layouts/bare"` likely raises MissingTemplate; the message is unmeasured.
  - config values of non-string types.
- file_store: malformed/non-multipart uploads, local write errors, and `create_success` callbacks for missing ContentMigration/SisBatch rows or other context types.
- files.rs:
  - bookmark pagination anchors;
  - `source_folder_id`;
  - destroy `replace=true`;
  - `create_pending` without a context;
  - a merged user's download;
  - an unported context_type;
  - inst_access JWT;
  - file_preview tokens, locks and 404;
  - locked HTML download render.
- show_html: the `replacement_chain_context_type` param, and a deleted file in another user's files while logged in.
- ctx_files: the assessment question show page.
- Smaller sites: media_tracks If-None-Match, verifier association checks, `show_thumbnail` corners, `update uploaded_data`, folders `source_folder_id`, and rce_config with a CDN host or a non-course context.
- Not `Fallback(` sites but still proxied:
  - files#destroy HTML outside a files context;
  - `download.:type` / file_preview outside a files context;
  - files#show HTML in a group;
  - the upload proxying.

## Notes

- Claude weekly usage was 72% at 43% of the week. That pace, plus about 40-minute build-slot queues per rebuild, is why this wave stops at net -12 rather than continuing into the service fakes.
