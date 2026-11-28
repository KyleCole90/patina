# Wave 12: courses (slot 9)

Pass 1 landed ten commits (about 62 cp11 requests), pass 2 three more (7), and pass 3 one more (about 17). The area is not finished: the items under "Not ported yet" can be ported and are left for a later pass. `/scratch/wave12-leftovers/courses/LOG.md` has the resume notes.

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

## Pass 3
- `5409628fa23`, about 17 cp11 requests:
  - **Pending invitation** (5 + `enrollment_invitation` 2): the user's own invitation on the course home. Without previews, the invitation is auto-accepted: Rust writes the session keys Rails writes and renders the "Invitation accepted!" notice. The next course page clears those keys. The Accept and Decline posts are ported, with the flash kept across the redirect. The preview GET still goes to Rails, because Rails renders it for an invited user with `check_for_readonly_enrollment_state`'s `html_notice`.
  - **`enroll_users`** with `role_id` (8): the Add People modal posts JSON or a form with `user_tokens`, `role_id`, a section and `limit_privileges`. New enrollments only, in the enrollments API's create domain. Courses with assignments still go to Rails, and so does re-adding an existing enrollment with the same role. Without assignments, `recompute_users_for_course` returns before it does anything, so no score recompute is needed. A recompute does exist (`grade_calculator::recompute_final_score`); the courses with assignments would need `SubmissionLifecycleManager` instead. Several users come back in id order: Rails' `User.where(id:)` has no ORDER BY, but a primary-key IN list returns rows in id order.
  - **Delete with enrollments** (2): the enrollments are deleted. Their enrollment-state update matches nothing, as in Rails, because it re-reads the scope after the flip. This also ports `User.update_account_associations`, the first port of it. That code goes to Rails when a new association would be created.
  - **Ping** (1): the fallback was stale, because the shared activity layer already records the activity.
- Not added: the Course policy's `session[:enrollment_uuid]` rule. Logged-in invited users can already read the course through `not_inactive_by_date`. The rule only matters for logged-out `?invitation=` links, and those stay on Rails, so nothing would call it.
- Found in slot 13's enrollments API create: it uses a 36-character hex uuid (`enrollments.rs` `random_uuid`), but Rails' `Enrollment#uuid` is 40 characters (`generate_securish_uuid`).
- Gates:
  - G1: w12-invite 60/60 (status, page, DB rows, decoded session keys, and the follow-up page), w12-enroll 90/90 (JSON and form bodies), w12-delete 24/24 (account associations and depths, touches), w12-ping 8/8.
  - G2, both modes: courses_spec 11/11, add_people 7/7, people_settings 20/20, new_enrollment_ui 2/2. courses_api_spec has the same 13 failing examples in both modes, all outside the check suite.
  - G3: the auto-accept GET and both POSTs were served by Rust (the preview GETs went to Rails), and the 6 single-user `enroll_users` posts in the spec run.
  - G4: a broken "Invitation accepted" notice failed courses_spec 155 and 165.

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
- Course home:
  - Invitation previews (2 GETs).
  - Coming Up and teacher to-do with DA due dates (3). Plan: move the dashboard's teacher to-do and Coming Up block (`dashboard/page_views.rs`, about 740 lines, which already handles overrides) into a function that takes the contexts. Then parameterize it for `contexts_to_link_to` and `show_legacy_todo_list`. Not started in pass 3.
  - The invitation, verification and embed params; web conferences; the license banner; and the self-enrollment and claim-course branches.
- `courses_for_user` with `course_progress` (3, courses_api_spec): needs `modules::progression::evaluate_for_modules`. The completed count reads progressions preloaded before the evaluation, while the current module reads the evaluated ones.
- Course create with `syllabus_body` (1): reuse the update path's processing (attachment associations, the `syllabus_updated_at` setting, versions).
- Courses under a non-default root account: `CourseShell::load_any_root` exists, but courses#show reads `shell.root` in many places that need auditing first. Most of cp11's 25 "course state or root" hits are other areas' handlers.
- `enroll_users` re-adding an existing enrollment with the same role (2), and with assignments (2).
- Concluded and section-limited roster pages, `copy_course` `date_shift_options`, and the 1-request tail in LOG.md.

## Cost
| Start-end (UTC) | Rust lines (crates) | Shared-layer commits | Slowdowns |
|---|---|---|---|
| 2026-11-27 15:35Z to 2026-11-28 17:10Z | +3560 / -126 | `69e3550c7f2`, `f03f909029c` | 6-slot cargo limiter with 20+ builds queued (25-40 min per release build); stale copies of my files left in the shared checkout by other workers; a commit lost when another worker held the lock from a worktree (re-landed by the coordinator); `fixDialogButtons` flakes under load |
