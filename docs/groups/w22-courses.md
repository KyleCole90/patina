# w22 courses

Wave 22 owner of `routes/courses*` and `routes/enrollments*` (sections and
terms live in `routes/enrollments/`). Slot 9. Base `e132e0b48a8`.

| | before (`e132e0b48a8`) | after (`22c0dbe7b9d`) | delta |
|---|---:|---:|---:|
| `Fallback(` in `routes/courses*` | 281 | 270 | -11 |
| `Fallback(` in `routes/enrollments*` | 26 | 22 | -4 |
| Total `Fallback(` in area | 307 | 292 | -15 |
| cp21 proxied in suite, in area | 1 | 0 | -1 |
| Unregistered Rails routes in area | 0 | 0 | 0 |

## Landed commits

- `17a9318e232` — `page: add will_paginate and course badge root`
  - `page::will_paginate`: the `AccessibleLinkRenderer` markup (inner
    window 4, outer 1) and its sorted, escaped query hrefs, for HTML pages
    that paginate with `will_paginate`. `assignments/pages.rs` and
    `accounts/settings_page.rs` keep their own copies (not migrated).
  - `ContentParticipationCount` rows take the course's root account
    (`set_root_account_id`), not the domain root. Seen on a cross-root
    `roster_user`.
- `22c0dbe7b9d` — `courses: close the cp21 hit and 15 fallbacks`
  - cp21 hit `course state or root`
    (`integration/users_controller_spec[1:3:3]`): `roster_user` loads the
    course under any root (`load_any_root`), as `get_context` does.
  - Closed: `roster_user id past i64` (RangeError 500 in the course
    context), `courses#user ambiguous sis_user_id` (unique index),
    `api_find with a non-numeric id` (sis_parse_id), `users page past
    i64`, `sections#users page past i64`, `course locale pronouns`,
    `terms_api#index paginated HTML` and `multi-page HTML`, `prior_users page
    param` and `more than one page`, `courses#index sort query params`,
    `confirm_action unknown event` (401), `courses#student_view _method
    override` (Rack::MethodOverride verbs), `enrollment_invitation
    cross-host referer` (`redirect_back_or_to`), `reset_content
    stuck_sis_fields`, `sections#show non-plain id`, `courses#reset_test_student`
    by a user who is not a test student (204, implicit render).
    `roster_user_services` refusal renders the 401 in the course.
  - `reset_content set_self_enrollment_code` now falls back only when no
    code exists. Section destroy checks `gradebook_settings` preferences,
    which is what Rails edits (not `gradebook_filters`).
  - Terms API ids use `api::format::api_id` (`1.xml` is a 404 there);
    the web route keeps a narrower `terms web format suffix`.
  - Pre-existing bugs fixed on the way (gate 1 found them):
    - `sections#users` Link `last` came from the page, not the count
      (multi-page). Now from `COUNT(*)` (`links_total`).
    - Test student rows: no `short_name`, `stuck_sis_fields` on user and
      pseudonym, `root_account_ids`; sections enrolled in scan order.
    - `cache_buster` (`no-store` + `Pragma`) on non-GET student view,
      leave student view, reset test student, enrollment invitation and
      web course reset.
    - Leave student view records no enrollment activity (no `get_context`).
    - Invitation accept and course reset recompute scores
      (`recompute_final_score_in_singleton`, the new course's
      `update_cached_due_dates`), like the enrollments API accept.
    - API section destroy touches the section, not the course
      (`@context` is the section on `/api/v1/sections/:id`).
    - Whitespace: terms `<title>`, `roster_user_services` paragraphs,
      `roster_user` Interactions Report link, enrollment delete link.
- This doc and the gate kit `rust/scripts/w22-courses/` (seed.rb, cases.py,
  run.sh, diff.py, gate2.sh, compare_gate2.py) are in the commit after
  `22c0dbe7b9d`.

## Gates

- Gate 1 (`rust/scripts/w22-courses/run.sh`, sets xroot, w22a, w22b, w22c,
  slot 9): 94 of 96 identical (HTTP and full DB row diff). The 2 left are
  the pre-existing `courses#index` row whitespace (plain `/courses` shows
  it too; recorded in w19-helpers-b). Tag-normalized, the pages match.
- Gate 2, check-suite examples, both modes: courses_api 427, enrollments_api
  221, sections_api 79, terms_api 47, course_json 43, account_admin_terms 7,
  people 75, people_settings 20, users 15, student_view_toggle 7,
  course_settings 54, courses 11, course_sections 19, course_index 18,
  courses_original 26, self_enrollment 20: all pass. `ALL=1
  integration/users_controller_spec`: 2 failures and 1 pending in both
  modes (they fail with Rails alone).
- Gate 4: `gate4-stuck.patch` drops the test student's `stuck_sis_fields`;
  the mutant fails 5 student_view cases on that column (65 of 72 identical), so gate 1 catches it.
- Write safety: `check.py` flags only the 3 pre-existing `bookmarks.rs` sites.

## Not ported, and why

- `GET /courses/:id/media_download.mp4` stays unregistered (owner `users`).
  Rails with no Kaltura plugin answers 500. The only spec hitting it
  (`integration/users_controller_spec[1:6:1]`) mocks `MediaSourceFetcher`
  and `ClientV3` inside the Rails process, so Rust can't pass it.
- `courses#notebook` with a non-HTML format: the page layer's `non-HTML
  format` fallback runs before the action (shared `page::serve`).
- Enrollment notifications (`enroll_user with notify=true`, `enroll_users
  invitation notifications`, `offer invitation notifications`): four
  broadcast policies with templates and delayed invitations. They only fall
  back when the `notifications` rows exist, which no check-suite spec
  seeds. Owner: notifications.
- The rest (292 sites) group as in w21-courses.md: LTI tabs and nav menu
  links, K-5/horizon/homeroom courses, roster_user login, SSO, avatar and
  MFA facets, observers/conferences/favorites side effects on enroll and
  section moves, course paces and temporary enrollments, YouTube scans,
  self-enrollment page variants, syllabus versions. None is hit by
  check-suite traffic.
- `courses#index` row whitespace (pre-existing, see Gates).
