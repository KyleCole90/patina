# Wave 6: page-shell (slot 5)

Gemini ran this slot ~3.5h and was cut off by a quota error. Opus took
over with no context: start 08:56 UTC, porting stopped 10:57, gates and
commits until ~12:30 UTC (each guarded commit queued ~30 min).
Leftovers. Gemini's commits 8873d6d1344 and 14c4be76c2f (RCE JWT):
rce_next_spec.rb fails 37 external and 38 rust. The sets match except
:1137, :1377 and :1403, which pass in both modes on rerun (flaky). The
37 shared failures are RCS panels left empty on slot 5, so the
discussions-pages RCE fallback can go. Discarded as unverifiable (copies
in /scratch/wave6-cancelled/page-shell/): a widget_dashboard ENV guess,
an unused borderless_lti template, and an unwired 204-line page/tz.rs.
Targets (Gate 3: cp5 fallbacks in the sampled spec files -> after):
- `session state` (76): a flash no longer falls back. ENV.notices gets
  flash_notices and the response rewrites the session without the flash.
  Sample (announcement/discussion permission, wiki_pages): 24 -> 0.
- `k5 account` (439) narrowed to `k5 user` (enrollment or admin under a
  k5 account), `k5 course`, and `k5 account with course creation
  settings` (courses#index lacks create_courses_right). Sample
  (course_index, module_selective_release, calendar2, assignments): 58 -> 56.
  These specs' users are k5 users, so the count barely moves until K5 is ported.
Gates:
1. page-parity SLOT=5: 35 same, 0 differ, 32/35 rendered by Rust. Its
   world has no flash or k5 case, so gate 2 covers those.
2. Both modes (examples/failures, same in external and rust):
   announcement_permission 27/0, course_index 23/0, discussion_permission
   64/0, wiki_pages 33/0, k5_dashboard_admin 10/0, courses 11/0,
   quizzes_taking 3/0, module_selective_release_teacher 86/0,
   calendar2_event_create 43/0, assignments 122/3 (the same 3 fail in both).
3. Run 2 Rust log: 2829 served by Rust. Top fallbacks belong to other
   groups (context_modules#index 62), then `k5 user` 56.
4. Negative control: with the k5 user check disabled, 9 of 10
   k5_dashboard_admin examples fail. Reverted.
Commits: d96c688b0f0 (shared session.rs: adds `flash` and
`page_state_besides_flash`, `unported_page_state` unchanged), a102ec4566d.
Remaining: `non-form request body` (78) comes from handlers on
api::serve rather than serve_json (modules, assignments, enrollments), so
their owners have to opt in. Not started: locale/time zone/pronouns, root
services (avatars), LTI tools, layout feature flag, course state or
root (account_model cross-root courses), unregistered /api/session.
