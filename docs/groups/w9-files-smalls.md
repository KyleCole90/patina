# Wave 9: files-smalls (slot 14)

Start 2026-11-26 15:50 UTC, end about 17:25 UTC. Base 0c31cb3f203.

## Done
- `GET /courses/:id/files/:id/file_preview` and `/users/:id/files/:id/file_preview`
  (`file_previews#show`): 3227ee6eea8. Rust serves the two redirect
  branches: Google Docs viewer (`text/plain`, PDF, Office types, the
  `public_url` with the uuid verifier) and `text/html` to `/preview`. It runs
  the read check, then the download check (`check_attachment_access`, the
  same one files#show uses), and logs the asset access as Rails does
  (`attachment_N`, category and group `files`, the enrollment type). cp8: 21 of
  23 requests were these 302s.
  Named fallbacks: anonymous, `access_token` / `sf_verifier`, missing file or
  wrong context (404 template), unauthorized or locked (401 and lock
  templates), files in modules (`context_module_action`), canvadocs on, InstFS,
  `file_association_access` JWT verifiers, images, media and no-preview
  templates.
- `content_migrations#index` for courses with start or end dates: fbf286882a3.
  `OLD_START_DATE` / `OLD_END_DATE` use `datetime_string(:verbose)` in UTC (the
  shell already refuses non-UTC zones). cp8: 5 requests.

## Gates
1. `SLOT=14 rust/scripts/files-smalls/http_diff.sh`: 24 of 24 identical (13
   earlier cases, 10 file_preview cases with refused outsider, anonymous and
   wrong-course requests, 1 dated import page). The asset_user_accesses rows
   written by Rails and Rust match field for field (checked by hand without
   the reset header).
2. `both-modes.sh --only "external rust"`: files_v2/files_spec.rb:278:307 (10),
   new_files_spec.rb:158:327 (6), user_content_post_processing_spec.rb:144
   (1), new_course_copy_spec (8 check-suite ids), new_content_migrations_spec
   (18): 0 failures in both modes.
3. Rust log: 23 file_preview requests `served="rust"` during gate 2 (the
   proxied ones were templates); 32 import page requests served by Rust (4
   proxied for `LTI tools`, from shared code, 2 for banks/unauthorized).

## Not done, and why
- `media_attachments_iframe` (54): every request 500s on Rails too, because
  the specs stub Kaltura in-process. Nothing to match.
- `groups/:id/files` (42+): no group page shell exists in Rust (`groups/show`
  falls back for the same reason). Shell is the prerequisite.
- `upload via url` (37): enqueues a Delayed::Job whose handler is a serialized
  Ruby executor; matching that YAML exactly is too risky.
- `content_migrations#index legacy page` (28): plugins, external tools and
  migration JSON with writes; more than the time left.
- collaborations (45), conferences (61), eportfolio (26): not started.

## Notes
- Possible bug, not fixed: `course_files_html` calls
  `user_course_membership_type(pool, user_id, course_id)`, but the function
  takes `(course_id, user_id)`, so the course files page logs a NULL
  `membership_type`.
- No shared-layer changes, no new dependencies. Two small queries added to
  `db/src/files_store.rs`.
