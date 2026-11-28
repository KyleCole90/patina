# Wave 12: courses (slot 9)

Pass 1 landed ten commits (about 62 cp11 requests); pass 2 landed three more (7 requests). The area is not finished: the items under "Not ported yet" can be ported and are left for the next pass. `/scratch/wave12-leftovers/courses/LOG.md` has the resume notes.

## Commits (cp11 requests moved)
- `69e3550c7f2` (shared, backwards-compatible) `Page.raw_env_keys` + `62a82e3b862` `courses#settings enable_alerts` (10).
- `f03f909029c` (shared, visibility only) `compute_enrollment_state` and `format_readable_grade` crate-visible.
- `5c6825fb0ca`: enrollment-state recalculation on course update (8), Recent Feedback (4 of the 23 dynamic-sidebar requests), modules home without progressions (9; Rails never evaluates them there), `?for_reload=1` (uses slot 16's `Page.flash_now`), `/courses/:id/details` (1), POST `test_student` routing, and a `mini_calendar` fix after `be43c67c6f0`.
- `423b34bc3e5` `context#roster_user` (8 of 15): `users/_name`, memberships, a self-viewer `users/_logins`, the 401 page, and the not-a-member flash redirect.
- `508cf4d54d9` (re-landed by the coordinator from `9d2004914dc`): blueprint set, unset and restrictions (5 of the 12 complex-field requests), plus `syllabus_body` with `process_incoming`, CanvasSanitize, attachment associations, the `syllabus_updated_at` setting, and simply_versioned versions. Course audit JSON now escapes `<>&`.
- `8dbddf3b035`: web JSON course update, `@course.as_json(methods:)` (3 in cp11, 8 in the gate runs).
- `6e69d2cbcef`: read-only CourseProgress (3) and conclude with enrollments (3), using Rails' order: recalculate states, then complete enrollments, then touch.
- `829118b7aa3`: modules home under selective release (5). This also fixed a bug the old fallback was hiding: Coming Up now counts overridden due dates.
- `a0a8c8fb34f`: `restore_version` (2).

## Pass 2
- Logged-out course pages: none left in my handlers. The one logged-out `/courses/N` hit in cp11 is a K5 subject page (page-k5's code); `/courses` is already handled by page-auth's `6ef4b47d377`.
- `e71281b42dc` (shared, backwards-compatible): moves the `/dashboard/stream_items` list into `dashboard::page_views::recent_activity_html(context, heading)`. The dashboard output is unchanged (G1 4/4).
- `04254be0c47`: course feed stream items (4). Courses with groups, or concluded courses, still go to Rails. G1 `w12-feed` 7/7; G2 on the 8 dynamic-sidebar spec files, 63/63 in Rust mode.
- `f849afea1ac`: wiki homes with rich front pages (3), via the pages port's `resolve_page_body` and `find_wiki_page`. Under `permanent_page_links`, `find_wiki_page` looks pages up through `wiki_page_lookups`. G1 `w12-wiki` 6/6; G2 courses_original 26 + accessibility_checker_app 22, 0 failures in both modes.

## Gates
- G1, all identical: alerts 7/7, recalc 12/12, reload 9/9, modprog 6/6, feedback 10/10, details 7/7, w11-home 11/11, roster_user 32/32 (with and without avatars, including bundle lists and asset access), blueprint 18/18, syllabus 14/14 (version YAML bytes), webjson 8/8, w10-update 11/11, w10-create 13/13, progress 9/9, conclude 4/4 (lock_versions match), selrel 6/6, restore 6/6.
- G2: 0 failures in Rust mode on alerts (22), account_admin_settings (28), course_settings (54), sub_accounts settings (8), courses_api (427, run 4 times), courses, courses_original, context_modules teacher homepage, student and menu_tools (166 together), people, people_settings and profile (146), blueprint_setting and blueprint_course_settings (13), syllabus_features (5), and da_calendar_dashboard (16). `fixDialogButtons` JS flakes hit different examples on each run under load; each one passed when rerun. `course_settings:451` and `blueprint_course_settings:94` also fail in external mode.
- G3, each on a fresh container: 96 course-home requests, 8 of 15 roster_user (the other 7 are the profiles variant), and 40 then 19 course-update requests were served by Rust. None of the fallbacks ported here appeared.
- G4: pointed `/details` at the wrong handler, and `course_settings_spec.rb:375` failed (1 of 54). Reverted.

## Real blockers
- roster_user with profiles enabled (7): slot 11's profile#show (`e17493b2e7d`) still falls back on its avatar block, which is the case profile_spec exercises.
- batch_update with `sis_course_id:` (3): `Api.map_ids` plucks SIS ids with no ORDER BY, and that order goes into the job arguments.
- `course locale` (non-en, 8, shared across areas): the port has no translation catalog.
- `group_weighting_scheme` (11+11): the code is in `writes.rs`, but wave12.md assigns it to slot 13.

## Not ported yet
- Course home: pending invitation (5; courses_spec, no assignments). Previews need the `session[:enrollment_uuid]` read rule, which the Rust Course policy leaves out; auto-accept needs session-cookie writes and a `flash.now`. Also: Coming Up and teacher to-do with DA due dates (3), the invitation, verification and embed params, web conferences, the license banner, and the self-enrollment and claim-course branches.
- `enroll_users` with `role_id` (8) and homeroom sync (2): both need the enrollment-creation core extracted from `enrollments/api.rs` `create` (slot 13's file; their handler must stay byte-identical). On top of that, `EnrollmentsFromUserList` runs `SubmissionLifecycleManager.recompute_users_for_course(update_grades: true)` (score rows) and its own user and observer touches.
- Course create with `syllabus_body` (1), `courses_for_user` with `course_progress` (3; not read-only, so it evaluates), delete with enrollments (2; needs a port of `User.update_account_associations`), ping activity (1; `Enrollment::RecentActivity`, the after_action on every course page), concluded and section-limited roster pages, `copy_course` `date_shift_options`, and the 1-request tail in LOG.md.
- From page-shell: courses under a non-domain root account.

## Cost
| Start-end (UTC) | Rust lines (crates) | Shared-layer commits | Slowdowns |
|---|---|---|---|
| 2026-11-27 15:35Z to 2026-11-28 12:45Z | +2436 / -110 | `69e3550c7f2`, `f03f909029c` | 6-slot cargo limiter with 20+ builds queued (25-40 min per release build); stale copies of my files left in the shared checkout by other workers; a commit lost when another worker held the lock from a worktree (re-landed by the coordinator); `fixDialogButtons` flakes under load |
