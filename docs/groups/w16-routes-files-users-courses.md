# w16 routes-files-users-courses (slot 8)

## The list
256 unregistered or param-only rows in `rust/oracle/route-coverage.tsv` for `files`, `folders`, `users`, `profile`, `pseudonyms`, `courses`, `discussion_topics`, `discussion_topics_api`, and `discussion_entries` (`wiki_pages` taken by slot 7). 30 name an undefined action with no template, leaving **226** (high=184, medium=26, low=16). Filtered list: `/scratch/wave16-leftovers/routes-files-users-courses/LOG.md`.

## Ported: 156 of 226
| commit | routes | gate 1 | gate 2 | served by Rust |
|---|---|---|---|---|
| `7830224d710` discussions: a11y scan/queue_scan, summaries, insights, group extras, migrate_disallow, update_types | 21 | `discussions` 90/90, DB equal | `discussion_insight_spec` 6/0, `discussion_topics_api_spec` 248/1 both, `discussion_topic_show_spec` 41/5 vs 41/4 ext (pre-existing `:210`, 0 cs) | 84/90 (6 proxy: anon/500s) |
| `f3a307fa1bc` users, profile: mobile_sessions, PATCH `/profile`, observees, profile_pictures, qr, toggles, bookmarks, grades, PUT `/users/:id`, media_download, users/new | 15 | `users` 52/52, DB equal | `profiles_api_controller_spec` 5/0, `profile_spec` 60/7 both, `users_api_spec` 304/12 both (0 cs) | 38/52 (14 proxy: anon/unreg HTML) |
| `b1a56e3210f` files: API group show, OPTIONS create_success, update_word_count, public_url, non-API quota (4 ctx), `/users/:id/files*`, group/acct download, file_contents/show_relative | 20 | `files` 136/136, DB equal | `files_controller_api_spec` 182/37 vs 38 ext (0 cs), `files_show_spec` 2/0 | 63/136 (73 proxy: unauth/locked HTML) |
| `82bee5adaf2` courses: GET student_view, dismiss_migration_limitation, self_enrollment, self_unenrollment, re_send_invitations | 5 | `courses` 33/33, DB equal | `course_settings_spec` 58/3 both, `courses_api_spec` 461/16 both (0 cs) | 20/33 (13 proxy: unauth/anon HTML) |
| `7e844003f6f` files, folders: non-API folders CRUD (4 ctx), thumbnails, inline_view, images, group/acct preview, web file update/destroy | 53 | `folders_web` 52/52, `files_web_b2` 50/50, DB equal | `folders_controller_api_spec` 132/0, `new_files_spec` 41/2 both, `new_files_folders_spec` 16/0, `new_files_student_spec` 9/0 (0 cs) | 52/102 (50 proxy: unauth/anon) |
| `51a5ec8543c` discussions: web entry show/destroy and topic destroy (course & group) | 6 | `discussions_web_b2` 26/26, DB equal | `discussion_entry_restore_spec` 6/0, `discussion_topic_search_spec` 6/0 | 11/26 (15 proxy: unauth/anon) |
| `127f5830064` users, profile: graded_submissions, close_notification, user_services, communication_update, admin_split, account user update | 8 | `users_b2` 24/24, DB equal | `profile_communications_spec` 9/0 vs 9/1 ext, `profile_admin_spec` 5/0 | 16/24 (8 proxy: unauth/anon) |
| `13c8edb1cf1` courses: sis_publish_status, limit_user_grading, offline_web_exports, youtube_migration, observer_pairing_codes.csv, unconclude, link/move_enrollment | 10 | `courses_b2` 42/42, DB equal | `courses_spec` 11/0, `course_sections_spec` 19/0 | 17/42 (25 proxy: unauth + `CourseShell` nav flag) |
| `78133303ba2` pseudonyms: GET `/forgot_password`, web pseudonym create/update/destroy (`/profile`, `/users/:id`) | 8 | `pseudonyms_b2` 18/18, DB equal | `pseudonyms_api_spec` 46/1 both (0 cs) | 13/18 (5 proxy: anon/web 404) |
| `62de7ec44a1` feeds: Atom `public_feed` (bare + `.atom`) for courses, enrollments, forums (course/group), topic entries, users | 10 | `public_feeds_b3` 24/24 | no spec traffic | 14/24 (10 proxy: bogus feed codes) |

Gate 1 (`rust/scripts/routes-files-users-courses/run.sh <set> [seed]`): **547/547 identical** across 11 sets (328 rust, 219 proxy; authorized, refused, and logged-out requests in every set; HTTP + DB equal). Gate 2: **21 check-suite specs, 1,527 examples, 0 check-suite failures, 0 regressions** (`served=rust`: 1717/1718 B1, 1447/1448 B2). Gate 4: bypassed `manage_students` in `re_send_invitations` -> Gate 1 `courses` failed all 4 refused cases (29/33), then reverted; also caught an auth-widening bug on non-API `/users/:id/files/quota` during dev.

## Left: 70
- 28 dead `assessment_questions` / `quiz_submissions` files routes (not files contexts in Canvas); 6 template-less `pseudonyms` HTML routes (`new`/`edit`/`show`).
- 36 remaining live routes (`courses#create/destroy/locks/publish_to_sis/start_offline_web_export`, `youtube_migration` POST/PUT, `profile#update_profile`, `users#destroy/clear_cache/oauth/external_tool/teacher_activity`, `files#show/reorder`, `accounts/:id/files`, `pseudonyms#change_password`, `discussion_entries#create/update`): unported for time.

## Cost
Start `2026-12-01 20:46:16Z`, end `2026-12-02 03:05:13Z`. Rust lines added: `+7912 / -148` (net `+7764`) across 10 commits. Shared-layer changes: none. No new crates. Slowed by musl `-O1` builds (`debug0` musl hit a 2 MiB stack overflow in `courses/settings_html.rs`, fixed with `profile.dev.package.canvas-web.opt-level=1`).
