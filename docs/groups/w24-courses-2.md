# Wave 24: courses round 2 (routes/courses*)

## Counts

- `Fallback(` in `routes/courses.rs` + `routes/courses/`: 159 at b468fd9928a,
  139 after (-20; 1 narrower site added: `course update csp save then
  failed save`).
- cp23 proxied counts for the area: 0 in suite, 0 out of suite (unchanged).

## Commits (on rust-port)

- 171f535685b courses: port update, nav, copy and roster writes

## What changed

- course update:
  - Content-only editors (`manage_course_content_edit` without
    `manage_courses_admin`) are limited to Rails' permitted params.
  - `homeroom_course_id` casts like ActiveModel Integer: a non-numeric
    string is nil.
  - The API writes `sis_course_id` into `sis_source_id`.
  - `disable_csp`: `save!` clears errors, so a bad `course_color` is
    stored raw. `csp_disabled` sits after the pre-csp setting keys.
  - Settings audits skip the before_save keys (`syllabus_updated_at`,
    `syllabus_master_template_id`).
  - A change to `restrict_student_future_view` or `restrict_student_past_view`
    runs `invalidate_access_for_course` for students and observers.
  - `render_unverified_error` sends no-cache headers.
  - Wiki role pages, event-only complete, delete and unconclude, and the k5
    tabs JSON are ported.
- courses#create keeps the error report meta without context.
  `turnitin_comments` is audited.
- reset_course: the template copy's migration settings are nested HWIA with
  `initiated_source` first. Site-admin API requests get Rails' 422.
- update_nav: full nav-menu-link sync; kept tabs stored as nested HWIA;
  invalid links render Rails' 422 page; cache-buster headers; logged-out
  HTML requests get the login redirect.
- copy_course:
  - `date_shift_options` of any shape is stored as nested HWIA. Without
    them, `adjust_dates` raises after the commit, as Rails does.
  - The new course uses model defaults only: NULL columns,
    `default_view` "modules", sorted `stuck_sis_fields`, no audit and no
    assignment group, enrollment state `lock_version` 1.
- unenroll and conclude users go through
  `enrollments::callbacks::transition`. That module gains
  `Event::Unconclude`.
- Shared edits: `accounts::csp::account_csp_locked` and
  `page::nav::course_defaults` are now `pub(crate)`, and `ruby_uri` gains
  `strip_host`.

## Left (owner)

- writes.rs (20):
  - syllabus_body rewrite (2) and syllabus versions (4): content/wiki.
  - account_id/root_account_id moves (2): accounts.
  - conditional_release (2): modules/conditional release.
  - remove course pacing overrides: course paces.
  - recalc temporary enrollment states: enrollments.
  - homeroom sync: courses (k5 sync job).
  - mixed event and fields: courses.
  - csp save then failed save: courses (rare: csp plus a name over 255).
  - default wiki page roles: content/wiki.
  - destroy with new account associations, conclude with enrollments:
    courses + enrollments.
  - offer invitation notifications, future-dated invitation:
    notifications.
- extra_actions.rs (20):
  - enroll_users (8): enrollments.
  - test student / student view (8): enrollments (test student creation,
    cascade destroy).
  - enrollment_invitation (2): enrollments.
  - copy_course shift and remove dates: content migrations.
  - roster_user_services: users (user services).
- home_html 31, tabs 15, roster_user 14 (avatars, user services, temporary
  enrollments and logins: users), misc 10, invitation 6, settings_html 5,
  and 18 in other files. None of these was started in this round.

## Gates

- Gate 1 (`rust/scripts/w24-courses2/run.sh b12`): 142/143 identical. The
  one diff is the proxied syllabus media iframe case (a Rails-vs-Rails
  timestamp). The round-1 kit (`rust/scripts/w24-courses/run.sh all`) is
  132/132. Cases include TA, content editor, unauthorized and logged-out
  users.
- Gate 2 (both modes, check-suite ids): courses_api 427,
  course_settings 54, tabs_api 30, courses_original 26, course_copy 9,
  new_course_copy 8, people 75. 0 failures on either side.
- Gate 4: an `is_ascii_alphanumeric` mutant of the homeroom numeric check
  fails gate 1 on 'true' and 'abc'. 3 of 5 cases were identical.
- write-safety check.py: 0 fallbacks after a write.
