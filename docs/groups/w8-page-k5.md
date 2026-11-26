# Wave 8: page-k5 (slot 1)

Opus (low effort), about 2 hours.

## Done
- `c40c4d0cda0` courses: render the K-5 courses index in Rust.
  `GET /courses` for K-5 users (23 `k5 user` + 2 `courses#index invited or
  k5/horizon enrollment` at cp7) now uses `Shell::load_k5` and ports
  `set_k5_mode(require_k5_theme: true)` (`k5_theme`, `k5_font` unless classic
  font or dyslexic font), the "All Subjects"/"Subjects"/"Subject" labels,
  `load_enrollments_for_index`'s student-only drop of elementary homerooms,
  and `Enrollment#allows_favoriting?` for the star column. The star column
  rule now follows `show_favorites_col_for_index?` for all three tables
  (it was "current always, past only with a favorite, future never"). Only
  `routes/courses/home_html.rs` (slot 9's file) changed; invited and horizon
  enrollments still fall back.

## Gates (binary: HEAD 23510ea0fe4 + the change, private worktree)
1. `SLOT=1 rust/scripts/page-k5/http_diff.sh`: 21/21 identical (9 users on
   `/` and `/courses`, K-5 teacher in the homeroom, anonymous). The HTML diff
   now also drops whitespace next to tags and trailing whitespace in class
   attributes: the classic courses index differed only in that.
2. course_index_spec (23), courses_original_spec (27), dashboard_spec (36):
   external and rust identical, 0 failures (5 pending in course_index).
3. `/courses`: 43 served="rust" in the gate 2 log; the remaining proxied
   ones are `k5 account with course creation settings`, `user_preference_values`,
   invited enrollments and visible groups.

## Remaining
- `k5 user` on `/courses/:id` (159, K-5 subject page): needs the
  `k5_dashboard` home view (TABS with `course_subject_tabs`, which tabs.rs
  refuses as `canvas for elementary tabs`; `latest_announcement` through
  `discussion_topic_api_json`; outcome proficiency; grading scheme;
  `OBSERVED_USERS_LIST`; self-enrollment). Too big for this run.
- Other course pages in K-5 courses (settings 10, discussions 10,
  assignments 11, calendar 6): `CourseShell` would need the K5Mode css and
  `@show_left_side` rule, then each page's elementary branches.
- `observer links` (68): the shell would need `@selected_observed_user`
  (cookie plus `observed_users` order); the pages behind it (`/` observer
  dashboard, courses#show observer enrollment) also fall back.
- `k5 account with course creation settings` (11): policy's
  `can_create_courses` lacks `active_k5_enrollments?`.

## Notes
- Security: no authorization changes; the index lists the same enrollments
  Rails does (students lose elementary homerooms, as in Rails).
- No new dependencies. Leftovers: none.
