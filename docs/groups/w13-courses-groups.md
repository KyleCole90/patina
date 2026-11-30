# Wave 13: courses-groups (slot 5)

About 75 cp12 requests moved in 15 commits (6 shared-layer). Gate scripts are in `rust/scripts/courses-groups/`. Each one diffs both servers on the same slot DB, or on twin fixtures where a request writes.

## Ported (cp12 requests moved)
- `63b5baf6e9d` (db), `36842c14295` (mod line), `867d36d39e7`: unregistered `GET /enroll/:code` (41). Logged out it renders the login confirmation layout, with or without self registration and terms. Logged in it renders confirm, already enrolled, `?enrolled=1`, full, closed and blueprint. G1 `w13-enroll` 45/45. G2 `self_enrollment_spec` 20/20 in both modes. G3: 35 served by Rust, 0 fallbacks.
- `540402d8aa2`: courses#settings with self-enrollment on (2), and `15a25c733e2`: the Conferences and Collaborations tabs on that page (a gap that existed before this wave). G1 `w13-settings-se` 8/8. G2 `course_settings` 54/54 external. In Rust mode the only failures were `fixDialogButtons` JS flakes, and they passed on rerun.
- `7bad5ed58d0` (shared serializers), `2e2600033f1`: roster `custom_links` with an admin analytics tool (5). G1 12/12. G2 in both modes: `courses_api` 427/427, `student_context_tray` 2/2, `analytics_2.0` 5/5.
- `759982e18f4`: groups#show with stream items (4), through the shared `recent_activity_html`. G1 `w13-group-stream` 14/14. G2 in both modes: `groups_pages_student` 60/60, `groups_pages_teacher` 43/43.
- `a292e97ad61` (shared `CourseShell::badge`), `b88b2a8f4d8`: course-home conference notices (2), with `badge_counts` placed where Rails puts it. Also the group `context#roster_user_services` page (2); the course version gains its JS bundle. G1 `w13-home-conf` 4/4. G2 in both modes: `dashboard` 36/36, `courses` 11/11, `courses_original` 26/26.
- `0a1d2981f81`: group category split groups when there are no unassigned students (1 of 9). G1 `w13-categories` 6/6. G2 `group_categories_api` 70/70 in both modes.
- `f3f32a406cb` (shared serializers): `course_json` viewer nicknames (2), term enrollment date overrides (2), and `Rows.course_tabs`. With `411f6a59995`, `include[]=tabs` on the courses API (2). G1 `w13-course-json` 16/16 and `w13-course-tabs` 6/6. G2 in both modes: `courses_api` 427/427, `course_picker` 7/7, `tabs_api` 30/30.
- `aae92b415a1`: Join this Course and Drop this Course on the course home (2). G1 `w13-home-selfenroll` 8/8. G2 `users_spec` 15/15 and `student_registration` 5/5 in Rust mode; external mode fails 1 registration example.
- `6d63c0e5f6e` (`k5_subject.rs`, page-k5's file) and `b223fce1ac4`: the student view user on the course home and roster (9), and the K-5 subject home under `?embed` (1). The K-5 change also leaves the test student out of `COURSE.is_student`, as `user_is_student?` does, and puts `badge_counts` where Rails puts it. G1 `w13-sv-k5` 8/8 (the student-view session is made on Rails by `POST /courses/:id/student_view`). G2 in both modes: `student_view_toggle` 7/7, `k5_course_dashboard_teacher` 30/30, `k5_course_dashboard_student` 24/24, `assignments_submissions_teacher` 7/7, `announcements_teacher` 11/11, `quizzes_teacher_students` 2/2. G3: no student view fallbacks were left.
- G4: a build with the "already enrolled" text broken failed exactly the 6 already-enrolled examples of `self_enrollment_spec`.

**Allowed differences:**
- groups#show and `user_services` render with `render stream:`. Rails omits the cookie-consent script and the empty `Object.assign(ENV, {})` trailer there, so those two blocks are dropped from the diff (a shared-layout gap).
- On a group's first view, `ENV.group` keys come in Rails' in-memory attribute order with no write, so they are compared as a set.

## Real blockers
- `assign_unassigned_members` with students to place (8): Rails shuffles them synchronously.
- `roster_user` profiles page (7): it renders `shared/profile_main` with another user's avatar block, and users-accounts' `profile#show` still falls back on that block.
- Appointment group groups listed without ORDER BY (5). Calendar broadcast notifications (5): there is no Message/BroadcastPolicy port.
- BigBlueButton and plugin conference cases (recording_ready 3, BBB 4, long_running `active?` 2, `calendar_event=1` 1, which only the BBB spec sends). The web conference invitation notification (2).

## Not ported yet (portable)
- `courses#index` with invited enrollments (2) needs Rails' `load_enrollments_for_index` bucketing.
- Course `nav_menu_links` (2) needs a new tab kind in `page/nav.rs`.
- The logged-out K-5 course home (1): the K-5 subject renderer (page-k5's `k5_subject.rs`) assumes a user.
- `include[]=needs_grading_count` (1), and single requests: claim created course, observer enrollment, csp_settings with tools, deleted course with a token, `reset_test_student` cascade, nested `date_shift_options`.

`course_settings_spec:812` (link validator) started failing in both modes after my gate fixtures went into `canvas_test_5`. Earlier this session it passed in both modes.

| Start-end (UTC) | Ruby lines (route-groups.md) | Rust lines (crates) | Shared-layer commits | Slowed by |
|---|---|---|---|---|
| 11-29 17:00Z to 30 01:15Z | courses 14,775 + groups-collab 7,567 + calendar 6,755 + dashboard 3,781 + enrollments 3,136 | +807 / -79 (scripts +755) | `7bad5ed58d0`, `a292e97ad61`, `f3f32a406cb`, `6d63c0e5f6e` (serializers, page, k5), plus db files `63b5baf6e9d` | release builds of 15 to 30 minutes under the 6-slot limiter; a stash pop that skipped untracked files on rebase; one edit made in the shared checkout by mistake (moved to the worktree, and the shared files restored to HEAD) |
