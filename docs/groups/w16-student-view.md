# w16 student-view

Slot 2. 2026-12-03. Log: /scratch/wave16-leftovers/student-view/LOG.md.

`Fallback(` sites whose reason names Student View (`git grep -i -E
'Fallback\("[^"]*(student.?view|fake.?student|reject_student_view)'`):
55 before, 29 after. All `Fallback(` in the touched files: 753 before, 727 after.

## What changed
- `82fd6a83002` shared: the gate world and one 401 helper.
  - `rust/scripts/student-view`: a course with a teacher, a student, its
    test student, a group, a conference, a collaboration and an eportfolio.
    The "sv" session is the teacher's test login plus the cookie Rails sets
    on `POST /courses/:id/student_view`, so both servers read a real
    `become_user_id` session. Cases go as sv, teacher, s1 and logged out.
  - `groups_collab::pages::reject_student_view_in`: the 401 page in the
    course or group context with the Student View message (`no-cache`, no
    Pragma, no head consent script, like a before_action render).
- `e74f6f9dba8` groups_collab: conferences and collaborations refuse after
  `require_context` and `require_config`, as Rails orders them: pages render
  the 401 above, JSON actions the JSON 401. The conferences and
  collaborations API indexes and members/potential collaborators were
  serving their lists to a Student View user (Rails: 403). Fixed.
- `9c23fb6f077` courses: settings, statistics, confirm_action, prior users,
  user_services (course and group), link_validator and module progressions
  needed nothing but the session to verify; the guards are gone.
  `courses#student_view` answers JSON refusals itself. Progressions listed
  the test student in `VISIBLE_STUDENTS`; `user_is_student?` leaves it out.
- `7ca2fa43a32` users/accounts: accounts pages and API, profile communication,
  conversations and `/inbox`, the dashboard (`/` and `/dashboard`, which
  redirected instead of refusing), eportfolios (refuse before
  `find_eportfolio`, so a missing id is 403 as in Rails), pseudonyms and
  `update_profile` now refuse in Rust.

## Gates
- Gate 1 (slot 2, both servers, HTTP + full DB rows, sv/teacher/s1/none):
  sv 62 of 63 identical across pages, api and writes. The one left is
  `/users/:id/page_views` HTML: Rust answers 406 for every user where Rails
  authorizes first (pre-existing, not Student View). Other non-sv diffs are
  untouched paths: conference JSON key order and `invitees_ids`, random
  etherpad URLs in Rails' own collaboration create, profile locale select.
  Normalized in the diff: whitespace between tags and in `class` lists, HTML
  comments.
- Gate 2 (release build, external and rust): 17 of 17 spec files OK, 0
  failures in both modes: collaborations, conferences, eportfolios and
  pseudonyms API; 4 collaborations, 2 conferences, student_view_toggle,
  eportfolios, course_settings, context_modules_progressions, profile,
  dashboard and course_modules2_student selenium.
- Gate 4 (own target `/scratch/cargo/student-view-neg`): replacing the
  message in `reject_student_view_in` turns all 8 sv conference and
  collaboration pages into DIFFs.
- write-safety `check.py`: 0.

## Left and why
- `page/context.rs` AccountShell (4) and `shell.rs` multi-course test
  student: accounts pages now refuse in `page_account_id` first; the
  remaining callers (files and others) aren't controllers that reject, so
  Rails renders there and that isn't modeled.
- HTML refusals inside `api::serve` handlers (collaborations#show, the HTML
  collaboration update, conference settings/join as non-HTML, web
  communication channels, POST student_view without a login or rights):
  the 401 page needs the page shell, which those handlers don't have.
- `courses#student_view` multi-section test student sync, `_method`
  overrides, a missing cookie key, reset_test_student out of Student View,
  enroll_users of a test student, users#show of a test student's
  enrollment, K5 homeroom: not reached by the check suite or the gate world.
- `assignments#show student view in a locale` is about the student
  perspective, not the test student (i18n).
- `profile_settings` (2): unreachable; the routes refuse first.
