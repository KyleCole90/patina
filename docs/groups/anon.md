# Logged-out access to public courses (cp12, slot 3)

Ported (served by Rust with nobody logged in):
- `GET /courses/:id/modules`, `/courses/:id/assignments`, `/courses/:id/quizzes`:
  `Shell::load_anonymous` when `@context.grants_right?(nil, :read)`, else the
  `render_unauthorized_action` login redirect (302 /login, `no-store`).
- `GET /courses/:id/quizzes/:id` logged-out redirect: adds Rails' no-cache headers.

Still proxied ("page without a login"): assignments#show, assignments#syllabus,
wiki_pages#show, files#index, discussion_topics index/show (public), courses#show
(k5 subject home), search. Wiki show and assignment show thread a non-optional
user through their rights helpers; each needs its own pass.

Gates:
- G1 `rust/scripts/anon/http_diff.sh`: 26 of 26 identical (public, private and
  public_syllabus courses, logged out; status, Location, headers, ENV, DOM).
- G2 check-suite ids, Rails-only vs Rust: context_modules_spec 49/49,
  assignments_spec 118/118, quizzes_public_spec 1/1, quizzes_student_spec 16/16,
  both modes.
- G3: modules 56, assignments 53, quizzes 1 served="rust", 0 fallbacks.
- G4: modules anonymous check inverted -> context_modules_spec:706 and :722 fail.

Shared-layer change (own commit): CourseShell rights with a nil user for the
anonymous shell, no badge_counts row, nil tutorial ENV; `anon_can_read_course`
and `no_cache` in auth/login_redirect.rs.

| | |
|-|-|
| wall clock | 2026-11-29 15:10Z - 16:50Z |
| Rust lines | ~100 added, ~40 changed |
| slowed by | release builds ~10 min each |
