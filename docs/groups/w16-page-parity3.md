# w16 page-parity3

Slot 14. Page gate `page-tools/pages_diff.py` (826 cases).

| Run | TOOLS=1 | TOOLS=0 |
|---|---|---|
| page-parity2 end | 780 | 770 |
| final (run 5) | 825 | 820 |

## Commits
- 1b51365d2be page: top-nav tools, LTI 2 subject tabs, 401 env (shared)
- bcf81bb3c43 users: preferences YAML with features_used
- 041f2f98d7b discussions: 401 consent script, edit scoping
- 4d6a4ed967d courses: roster user, settings, submission 401s
- 3df1c11068e dashboard: sidebar login, observer planner
- d96abd7321c calendar: POST_TO_SIS via sis_grade_export_enabled
- c54c9aa2525 quizzes, rubrics: edit/show markup
- 0cedee5bafd auth: provider forms match the Rails partials
- 68a17d272c2 scripts: gate sorts courses_with_grades and the
  users#grades course_details rows (Rails has no ORDER BY)

## Gates
- Gate 1: run 5 above. Write safety check: 0 fallbacks after a write.
- Gate 2 (rust mode, 0 failures): admin_authentication_providers,
  authentication_providers_api, calendar2_general, dashboard_sidebar,
  k5_course_dashboard_student/teacher, k5_course_grades_student,
  discussions_edit_page, profile_communications, quizzes_edit_quiz_teacher,
  rubrics_form, student_grades_page, people/users. Rails-only
  (external) had 1 failure in profile_communications, passing via Rust.
  A subset: the other calendar2 and K-5 check-suite files weren't run.
- Gate 4: dashboard sidebar handler returning an empty page,
  own target dir: dashboard_sidebar_spec 9/9 fail (9/9 pass on the build).

## Left
- Quiz show tools-off (5 cases): Rust adds `padless-content`; Rails sets
  `@padless` after render. quizzes-a's area, not touched.
- tp /calendar score_metadata rows: pre-existing, not looked into.
- page/ `Fallback(` sites: 188 before, 188 after. Not started; the
  parity rounds and the auth provider form rewrite (51 hunks hidden
  behind the first diff) took the session. Top reasons: root account
  setting (8), user row, student view user, k5 user, brand account
  below the root (4 each).
- New fallbacks (pre-write): auth_providers with a globally configured
  provider plugin; an existing SAML provider whose account has no
  saml_entity_id (Rails saves the account); discussion edit with a
  temporary enrollment.
- Unit test auth::sns::tests::region_and_escape fails at HEAD
  (71ccbe7afc1); not mine.
