# w16 fuc-tail2

Tail of `w16-fuc-tail.md`. Harness: `rust/scripts/fuc-tail2/`
(`cases.py` adds five sets to the fuc-tail ones; `seed_tail2.rb`
adds a second course and two lockable assignments). Log:
`/scratch/wave16-leftovers/fuc-tail2/LOG.md`.

## Commits
- 6a19e328ca4 serializers: `assignment_lock_info_unchecked`.
- 24c5821a732 page: YouTube tab only with a Studio tool.
- 76e3367b5cb page: unauthorized page in user/account contexts.
- 43f90357575 web: the routes and refusals below.

## Ported
- `GET /users/:id/teacher_activity/student/:id` (the student report;
  the course report was already Rust).
- `GET /courses/:id/locks` for assignments, admin or not (quiz and
  topic assets, and a lock that unlocks within the hour, fall back).
- `PUT /courses/:id/youtube_migration/scan/:id` (404 when missing),
  and the refusals of `POST .../youtube_migration/convert`.
- `GET /courses/:id/start_offline_web_export` and
  `offline_web_exports`: the 404 page when exports are off.
- `POST /{courses,groups}/:id/discussion_entries`: refusals.
- Unauthorized and login pages Rails renders for file, folder,
  `show_relative`, other user files, entry show, `student_view` and
  `users#admin_split`, now in user, account and group contexts too.
- `observer_pairing_codes.csv` plain 401s.
- Course nav and the tabs API no longer proxy on the YouTube tab
  when no Studio tool exists (`has_studio_integration?`).

## Proxy rows: 129 to 58 in the fuc-tail sets

## Gates
- Gate 1: 20 sets, 694 cases, 693 identical. The diff is
  `users#grades` course order for a student in two courses: the
  Rust query has no ORDER BY (not touched here; passed the run
  before).
- Gate 2: 9 spec files (tabs_api, course_settings, student_view
  toggle, interactions_report, files specs, files_controller_api),
  external vs rust: no check-suite failures in either mode; rust
  fails no example external passes.
- Gate 4: teacher_activity without the teacher check, own target
  dir: the 4 unauthorized student report cases fail.

## Left, and why
- `users#destroy` cascade: enrollment destroy side effects
  (scores, observers, group memberships) aren't modeled.
- `files#reorder` with sub folders: Rails 500s through
  ErrorReport; the exact exception and report rows need the rescue
  path ported.
- `courses#create`, `destroy`, `publish_to_sis`: large write side
  effects (SIS batch, course defaults, delayed jobs).
- `profile#update_profile`, `pseudonyms#change_password`: password
  policy and session invalidation not ported.
- `accounts/:id/files` page, `files#index` for group users,
  quiz/topic locks, discussion entry create itself.
- `users#external_tool`: skipped per brief.
