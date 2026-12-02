# w16 fuc-tail

Tail of `w16-routes-files-users-courses.md`: its live routes left for
files, folders, users, profile, pseudonyms, courses and discussions,
and the fallbacks behind its gate 1 "proxy" rows. Harness:
`rust/scripts/fuc-tail/` (`cases.py` adds five sets to the previous
worker's). Log: `/scratch/wave16-leftovers/fuc-tail/LOG.md`.

## Commits
- d983b6ec64a discussions: `update_entry_message` no longer marks an
  entry edited or adds a version when no `message` param is sent.
- 13f85052c4c groups_collab: unauthorized page in a user context.
- 8e06c56f098 web: the routes and refusals below.

## Ported: 13 of the 36 live routes
- `POST /api/v1/users/:id/clear_cache`, `DELETE /api/v1/users/:id`
  (users with no enrollment/group cascade), `GET /oauth`
  (`google_drive` with the plugin off).
- `POST /api/v1/courses/:id/youtube_migration/scan`.
- `POST /{courses,groups,users,accounts}/:id/files/reorder` (folders
  without sub folders; Rails 500s on those).
- `GET /files/:id` bare HTML: the viewer's own files and the
  unauthorized page.
- `PUT/PATCH /{courses,groups}/:id/discussion_entries/:id`.

## Proxy rows removed: 90 of 219
JSON refusals (logged out 401, unauthorized 403) on files, folders,
quota, public_url, inline_view, courses (sis_publish, limit_user,
unconclude, link/move_enrollment, re_send_invitations), users and
discussions web routes now answer in Rust (`files::web_refuse`,
`web_refuse_no_store` where Rails keeps `no-store`). File download
HTML refusals in a course or bare context render the unauthorized
page. 129 proxy rows remain in those sets.

## Gates
- Gate 1: 15 sets, 602 cases, all identical (rows compared on writes).
- Gate 2: 11 spec files, external vs rust: same failures everywhere;
  rust passes one more files_controller_api example (:1750).
- Gate 4: `users#destroy` without `mark_user_deleted`, own target dir:
  both destroy cases fail on rows.

## Left: 23 live routes
- `courses#create/destroy/locks/publish_to_sis/start_offline_web_export`:
  course creation and cascades, `locked_for` hashes, the SIS plugin
  raise, WebZipExport jobs.
- `youtube_migration` PUT scan and convert.
- `profile#update_profile`, `pseudonyms#change_password`: password
  and channel flows.
- `users#external_tool` (LTI owner), `users#teacher_activity`.
- `accounts/:id/files` (react_files), `discussion_entries#create` web.
- Remaining proxy rows: mostly HTML refusals (group/account/user file
  pages, student_view, profile pages for unregistered users), course
  navigation flags and `users#files` other-user cases.
