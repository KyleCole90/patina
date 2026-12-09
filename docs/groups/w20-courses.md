# w20 courses

Wave 20 owner of `routes/courses` and `routes/enrollments` (sections live in
enrollments). Slot 9.

| | before (b6cc6d6f42a) | after |
|---|---:|---:|
| `Fallback(` in routes/courses | 396 | 378 |
| `Fallback(` in routes/enrollments | 67 | 55 |
| cp19 proxied in the area (check suite) | 0 | 0 |

cp19's 69 proxied requests (62 jwts refresh, 5 notification feed type,
1 graphql, 1 mock_lti) and its unregistered list have nothing in courses,
sections or enrollments, so this wave worked the Fallback sites the specs
don't reach.

## What changed

- **ErrorAt::no_badge** ("error pages: ErrorAt no_badge for api_find 401s"): `courses#destroy` finds its course
  with `api_find`, not `get_context`, so its 401 page has no
  `badge_counts` and writes no `ContentParticipationCount`. The course shell
  loads with `defer_badge`.
- **Manually created courses account** ("accounts: mcc account create as Rails does"): the shared
  find-or-create now sets `stuck_sis_fields` (`name,parent_account_id`) and
  queues `Account.invalidate_inherited_caches` for every inheritable setting,
  as `Account.create` does.
- **courses** ("courses: refusals and mcc pages answer here"):
  - Web refusals render in Rust: `web_require_user` for a logged-out user and
    `web_refuse_at` for the 401 page in context. This covers destroy, create,
    update (no `@context`: the no-context 401), sis_publish, unconclude,
    link_enrollment, move_enrollment, re_send_invitations, reset_test_student
    and link_validator.
  - `courses#create` (web), `copy` and `copy_course` find or create the
    manually created courses account (`manually_created_courses_account`).
    copy_course no longer falls back to the domain root.
  - The roster with the People tab hidden redirects to the course with
    `page_disabled_for_course`.
  - link_enrollment and move_enrollment use `find_id` semantics, so a
    missing id is a 404.
  - self_(un)enrollment and offline web exports answer 404s.
- **sections and last_attended** ("sections: HTML forms and last_attended here"):
  - The HTML forms for sections create, update, destroy, crosslist and
    uncrosslist redirect with Rails' flash messages.
  - Every action runs ApplicationController's hoisted `require_user`.
  - Web answers get `cache_buster`'s `no-store`.
  - A new section joins its course's account chain in
    `course_account_associations`.
  - Crosslist associations keep the chain's insert order.
  - Names over 255 characters get the `too_long` error.
  - sections#show 404s render in the course, and its markup matches Rails'
    whitespace.
  - `PUT /api/v1/courses/:id/users/:id/last_attended` is new.
- **gate kit** ("scripts: w20-courses gate kit"): `rust/scripts/w20-courses/` holds the seed,
  cases, `run.sh SET` (gate 1, slot 9) and `gate2.sh`.

## Gates

- Gate 1 on slot 9, per set:

  | Set | Identical |
  |---|---:|
  | refuse | 28/29 |
  | sections | 24/24 |
  | crosslist | 11/11 |
  | uncrosslist | 5/5 |
  | roster | 4/4 |
  | misc | 9/9 |
  | last_attended | 10/10 |
  | show_format | 4/5 |
  | copy | 2/5 |
  | create | 1/4 |

  The residual diffs:
  - `accounts.lti_guid` is random on each side when the mcc account is
    created.
  - copy_course falls back with "copy_course auditor partition missing"
    inside a rolled-back transaction (the test database has no auditor
    partition), so course ids shift by one.
  - `/courses/1.png` is a Rails 500.
- Gate 2: the 12 check-suite spec files had 0 failures in both modes:

  | Spec file | Examples |
  |---|---:|
  | enrollments_api | 221 |
  | sections_api | 79 |
  | courses_api | 427 |
  | course_sections | 19 |
  | cross_listing | 5 |
  | courses | 11 |
  | course_settings | 54 |
  | sections_teacher | 3 |
  | people | 75 |
  | course_copy | 9 |
  | new_course_copy | 8 |

  With `ALL=1`, application_spec fails the same 8 examples in both modes.
  security_spec fails 13 in Rust against 9 external, the same 13 as the
  users worker's HEAD-binary baseline (remember-me and masquerading).
- Gate 4: a mutant that drops the new section's association sync shows
  `course_account_associations` rows only in Rails.
- write-safety check.py reports 0, and table_tests pass.

## Left, and why

- **sections#users**: not registered; needs `UserSearch` scoped to a section.
- **start_offline_web_export POST**: needs `MustViewModuleProgressor` and
  `Rails.cache`.
- **Course events from unexpected states**: the `halted_because` error JSON
  needs a Rails probe.
- **roster_user**: the account admin viewer isn't covered.
- **Observer links**: they live in the page shell (accounts-shell and
  assignments).
- **users#show enrollment state**: owned by the users area.
- **course_reports**: owned by accounts-shell.
- **limit_user HTML** and **courses#locks logged out**: one-off reasons.
- **Non-HTML formats on a missing course** (`/courses/999999.png`): Rails'
  404 page there differs in its head and writes an ErrorReport. This stays
  with Rails.
- **copy_course in the test database**: falls back on the missing auditor
  partition.
- **The remaining ~430 Fallback sites**: mostly locale, format and rare-state
  reasons. No check-suite spec reaches them.
