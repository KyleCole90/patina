# Wave 7: files-smalls (slot 14)

Start 2026-11-25 20:30 UTC, end about 23:10 UTC (2-hour timebox).

## Done
- `GET /courses/:id/content_migrations` HTML (`content_migrations#index`, InstUI page, `instui_for_import_page` on): 35384df9d24. cp6 had 69 unregistered requests on this path. In the gate 2 run, 23 of 61 were served by Rust.
  - Still on Rails, by named fallback: legacy page with the flag off (22, `content_migrations_spec`, `course_copy_spec`), course with start or end date (`datetime_string :verbose`, 5), course with question banks (Rails builds `QUESTION_BANKS` from an unordered relation whose ids `js_env` leaves as integers; the shared layout stringifies every `id`, so porting needs a layout change), unauthorized (Rails renders the 401 page). Shell fallbacks (`LTI tools` 9, `layout feature flag`, `course state or root`) belong to page-shell and layout.
  - Side effect ported: `Folder.root_folders(@context)` creates the root folder, after the permission check.

## Gates
1. HTTP parity, `SLOT=14 rust/scripts/files-smalls/http_diff.sh`: 5 of 5 identical (teacher, teacher on an empty course, account admin, course with a bank via fallback, refused student 401).
2. `both-modes.sh --only "external rust"` on the 70 check-suite examples in `content_migrations_spec`, `new_content_migrations_spec`, `course_copy_spec`, `new_course_copy_spec`, `planner/tutorials_spec`: external 70/70, rust 70/70.
3. Rust log for the route during gate 2: 23 `served="rust"`, 38 proxied (reasons above).

## Security
- Authorization matches `authorized_action(@context, GRANULAR_MANAGE_COURSE_CONTENT_PERMISSIONS)` and runs before any write. Anyone else falls back to Rails, which renders the 401 page.
- `SHOW_BP_SETTINGS_IMPORT_OPTION` checks `manage_courses_admin` and `manage_master_courses` on the course's account through the policy crate. Folder names are HTML-escaped in `FOLDER_OPTIONS`.

## Not started (largest first)
Upload preflights `POST /api/v1/courses/:id/files` (39) and `/api/v1/users/self/files` (28); `media_attachments_iframe` (54, needs `media_attachment_api_json` and the verifier rules); `groups/:id/files` (52 with folder paths) and `groups/show` (21), both blocked on a group page shell (`page/context.rs` has only course and account shells); collaborations (45); conferences (61); eportfolio show (26); `jobs#index` HTML (13, needs a site-admin account layout).

## Cost
Rust lines added: about 230 (`routes/migrations/import_page.rs`, 3 queries in `db/migrations_rows.rs`). No shared-layer changes, no new crate dependencies. Slowed by a shared tree that did not compile (built from a private worktree) and about 45 minutes waiting on the commit-guard queue.
