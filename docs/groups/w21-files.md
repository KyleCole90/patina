# w21 files (slot 13)

Area: `rust/crates/web/src/routes/files*`, `routes/migrations*`, `routes/respondus*`, and shared `files_store` / attachment serializer helpers.

## What changed

| Commit | Status | What |
|---|---|---|
| `23d3f52d8b5` | Landed | `serializers: port attachment preview_url (canvadoc)` — eliminates the `cp20-rust` check-suite proxy hit `attachment preview_url (canvadoc)` (1 -> 0). |
| `48810a133ef` | Landed | `files: port cp20-proxied paths, module locks, canvadocs` — eliminates all 17 `cp20-proxied` hits in `files_spec.rb` (13) and `context_module_spec.rb` (4): module-prerequisite file locks (`locked_for?`), `files#show` HTML/JSON canvadocs, `file_preview` canvadocs, `rce_linked`, `files#reorder` HTML, `inline_view` wrap, `sf_verifier` expiry/files-domain, InstFS safer redirect/direct download, assignment/AQ attachments, and mismatched-user verifier redirects. |
| `60b082611c9` | Landed | `migrations: add content_shares#add_users and cut fallbacks` — registers & ports `POST /api/v1/users/{user_id}/content_shares/{id}/add_users`; cuts `routes/migrations*` `Fallback(` from 46 to 23 (0 remaining in `content_shares.rs`, `exports_page.rs`, `user_exports_page.rs`). |
| `req.1796945720982530203.akyu` | Queued in `/scratch/wt/commit-queue` | `respondus: port QTI replace, dup MD5, MIME, edge cases` — ports `ReplaceServerItem` `clear_for_replacement` for `Quizzes::Quiz` and `AssessmentQuestionBank`, duplicate MD5 root-attachment deduplication, `File.mime_type` sniffing (`file --mime --brief --raw -- -` validated against `mime_types.yml`), and SOAP/auth edge cases; cuts `routes/respondus*` `Fallback(` from 69 to 49. |
| `req.1796953819843510428.f3Wn` | Queued in `/scratch/wt/commit-queue` | `files: sweep 81 fallbacks across routes/files` — ports `canvadoc_session#show/create`, `rce_linked`, `image_thumbnail` verifier, `inline_view` module/group logging, web folders/files 400/404 & deleted update & destroy parity, `media_objects` root-folder creation, `show_html` module-item inline redirect & access logging, `file_preview` user-context media page, `reset_verifier`, `safe_domain`, and `ctx_files` edge cases; cuts `routes/files*` `Fallback(` from 283 to 202. |

## Gates

- **Commit 1 (`23d3f52d8b5`):** Gate 1 12/12 identical; Gate 2 `rce_next_spec.rb`, `files_controller_api_spec.rb`, `submissions_api_spec.rb` 0 Rust-only failures; `canvadoc_tests` 2/2, `table_tests` 1/1; `write-safety/check.py` 0.
- **Commit 2 (`48810a133ef`):** Gate 1 (`rust/scripts/w21-files/run.sh`) 47/47 identical; Gate 2 `files_spec.rb` (18 vs 18), `context_module_spec.rb` (0 vs 0), `file_previews_controller_spec.rb` (10 vs 10), `files_controller_api_spec.rb` (37 vs 38) — 0 Rust-only failures, 256 `served="rust"`, 0 `files`-area proxied; `write-safety/check.py` 0.
- **Commit 3 (`60b082611c9`):** Gate 1 (`rust/scripts/w21-files/run_c3.sh`) 25/25 Rust-served (23 exact + 2 unordered Postgres receiver order); Gate 2 0 Rust-only failures (98 `served="rust"`, 0 `served="proxy"`); `write-safety/check.py` 0.
- **Commit 4 (Respondus, queued):** Gate 1 (`rust/scripts/w21-files/run_c4.sh`) 19/19 identical (100% Rust-served, full HTTP + public DB diff); `rust/scripts/respondus/run.sh` flipped `int param` and `publish import docx-like zip` from proxy to Rust; Gate 2 `gems/plugins/respondus_soap_endpoint/spec_canvas/integration/respondus_endpoint_spec.rb` 12 examples / 3 failures in both modes (0 Rust-only failures, 29 `served="rust"`, 0 `served="proxy"`); `write-safety/check.py` 0.
- **Commit 5 (Files sweep, queued):** Gate 1 (`rust/scripts/w21-files/run_c5.sh`) 25/25 identical (100% Rust-served); Commit 2 regression Gate 1 (`run.sh`) 47/47 identical; Gate 2 across 7 specs (`files_spec.rb`, `files_controller_api_spec.rb`, `file_previews_controller_spec.rb`, `canvadoc_sessions_controller_spec.rb`, `folders_controller_spec.rb`, `folders_controller_api_spec.rb`, `media_objects_controller_api_spec.rb`, 443 examples total) 0 Rust-only failures (364 `served="rust"`, 0 `served="proxy"`); `table_tests` + `routes::files::` 6/6; `write-safety/check.py` 0.
- **Gate 4 (negative control):** `rust/scripts/gate4.sh` mutating `canvadoc_session#create` missing-param error message in `rust/crates/web/src/routes/files/canvadoc_session.rs` failed Gate 1 (`0 of 1 identical`, `DIFF canvadoc create missing attempt 400 (rust)`) and reverted cleanly.

## Counts

- **`Fallback(` in area (baseline `be5a2440620` -> after Commit 5):** **391 -> 274 (-117 net)**
  - `routes/files*`: 276 -> 202 (-74 net; Commit 2 added 7 guards to 283, Commit 5 cut 81)
  - `routes/migrations*`: 46 -> 23 (-23)
  - `routes/respondus*`: 69 -> 49 (-20)
- **Proxied / unregistered hits addressed:**
  - `cp20-rust` `attachment preview_url (canvadoc)`: 1 -> 0
  - `cp20-proxied` (`files_spec.rb` 13 + `context_module_spec.rb` 4): 17 -> 0
  - Unregistered `content_shares#add_users`: 1 -> 0

## Left, and whose it is

- `GET /courses/:id/media_download.mp4`: lives in `users` (`routes/users.rs`). `spec/integration/users_controller_spec.rb:341-351` installs in-process RSpec mocks (`expect(MediaSourceFetcher).to receive(:new)`) and the action calls `CanvasKaltura::ClientV3`, so it must stay proxied.
- `docviewer_audit_events#create`: already ported by `submissions` (`46a2493e3ed`).
- Remaining 274 `Fallback(` sites in the area:
  - **External services / non-test-mode plugins**: Kaltura (`media_objects`, `media_tracks`, `media_player`, `services_api`), Canvadocs HTTP (`canvadoc_session`), InstFS production (`safe_domain`), Bedrock (`smart_search`), `asset_user_access_logs` plugin, safer files domain outside test mode, `file_session` outside test mode / voided sessions.
  - **Unported Rails HTML/ERB templates & Rails 500 `error_reports`**: `file_preview` 404/no_preview/unauthorized templates, `files#show` HTML inline/media/study_assist/deleted/other-user views, `media_player` HTML, `react_files` unauthorized/tab-disabled HTML, `create_pending` missing/bad `context_code` (500 HTML), `folders#create`/`update` and `files#update` missing nested param hashes (500 HTML).
  - **Complex Rails callbacks / cross-domain operations**: `ReplaceServerItem` orphan graded quiz `build_assignment`, `files#destroy replace=true` & blueprint children, `folders#create source_folder_id` / `parent_folder_path` / `folders#update recurse`, `create_file` with `submit_assignment`, `estimated_duration_attributes`, differentiated file visibility, `bookmarked` pagination anchors, `content_migrations` complex types / `SelectiveData`, `content_exports` / `epub_exports` / `web_zip_exports` / `master_courses` blueprint sync.
  - **Unmodeled SOAP/XML/Marshal wire shapes**: `respondus/soap.rs` (26 sites: MIME SOAP, non-UTF-8, malformed XML, multi-ref, structured params) and `respondus/context.rs` (5 sites: Ruby Marshal links/metadata).
