# Wave 12: courses (slot 9)

Pass 1 landed ten commits (about 62 cp11 requests), pass 2 three more (7), pass 3 one more (about 17), and pass 4 five more (about 25). The items under "Not ported yet" are still open; none of them is a real blocker. `/scratch/wave12-leftovers/courses/LOG.md` has the resume notes.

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

## Pass 4
- Shared commits (each backwards-compatible):
  - `43bdf8c7865` (db): `recompute_slm_for_users_with_grades` (`recompute_users_for_course` with `update_grades: true`). It also moves the `EffectiveDueDates` query out of `recompute_slm`, unchanged, as `effective_due_date_rows`.
  - `435598b7ced` (page):
    - `Page.flash_cleared` (`flash[key] = nil`). The unauthorized page keeps the nil key for the next request, as Rails does.
    - `Shell::load_k5_observed_nicknames_embed`.
    - `nav::course_tabs_api`: hidden external tools stay for admins, as in `tabs_available(api: true)`.
  - `3d7404b4c7c` (serializers): `tz_name` maps Rails zone names through `ActiveSupport::TimeZone::MAPPING`, dumped from Rails.
  - `730bc3959be` (dashboard): the sidebar's teacher to-do and Coming Up block becomes `teacher_todo_and_coming_up(TodoScope)`. The dashboard output is byte-identical: 14 of 14 `/dashboard` and `/dashboard-sidebar` responses compared between the pre-pass-4 binary and the final one. Every dashboard case in layout-dashboard's `http_diff.sh` passes.
- `2e4d3b7eaa7` (courses):
  - **`enroll_users` in courses with assignments:** it runs the SLM recompute with grades. Re-adding an unchanged, active enrollment in the same section returns it as is, the way Rails does (`e.changed?` is false). A re-add that would change or reactivate a row still goes to Rails.
  - **The multi-user list:** `User.from_tokens` uses `User.where(id:)` with no ORDER BY, so Rails' order isn't defined. The port lists users in id order, and the gate compares the JSON as a set.
  - **Invitation preview page:**
    - the `shared/_dashboard_invitation` banner (plus `authenticity_token` while forgery protection is on);
    - `check_for_readonly_enrollment_state`'s `html_notice`;
    - the preview notice left in the session flash.
  - **The `invitation`, `verification` and `embed` params on courses#show:**
    - `embed` changes nothing outside K-5, and K-5 still goes to Rails.
    - `verification` stores `claim_course_uuid`.
    - An `invitation` naming no pending enrollment renders the normal page.
  - **`user_is_student` and `participate_as_student`:** the course home now uses `user_is_student?` (course ENV, Recent Feedback, web export) and `participate_as_student` (`IS_STUDENT`, the modules home) where Rails does, instead of "any student enrollment". `OBSERVED_USERS_LIST` only lists the user when they have an `active_or_pending_by_date` enrollment.
  - **Coming Up and the teacher to-do on the course home,** through the shared renderer with `contexts: [@context]`, including DA due dates. `select_available_assignments` drops assignments in a course where the user has no `active_by_date` enrollment.
  - **`courses_for_user` with `course_progress`:** `evaluate_for` runs on every module. `next_requirement_url` uses the evaluated progressions, and the completed count and `completed_at` use the preloaded ones, as in Rails. The URL host is `HostUrl.context_host`. This also fixes the read-only and bulk progress endpoints, which used the request host.
  - **Create with `syllabus_body`:** it reuses the update path. That covers `process_incoming`, CanvasSanitize, `syllabus_updated_at`, the attachment associations, and the first simply_versioned version (schema order, `user_id`).
  - **The tail:**
    - the confirm_action, prior_users and courses#show unauthorized pages (prior_users now grants on any of its rights, as Rails does);
    - `users/sis_user_id:` and `users/self` on courses#user, and `root_account_id=self`;
    - Rails time zone names on update;
    - `effective_due_dates` with overrides;
    - `update_settings` with `course_color` and `friendly_name` (the audit now walks `Course.settings_options` order);
    - hidden external tools in the tabs API;
    - the My Groups table on `/courses`. `current_groups` also has no ORDER BY, so the gate compares the rows as a set.
- Found:
  - **Section-limited TA counts:** the shared needs-grading count (`AssignmentRows`) limits a section-limited TA to their sections, but Rails' to-do list counts every section. This shows on the dashboard too. The course home sends that case to Rails, and the dashboard behavior is unchanged.
  - **The dashboard's invitation banner** has no `authenticity_token` while forgery protection is on (the course home adds one).
  - **The pass 1 modules-home markup** is whitespace-compacted, so layout-dashboard's line-based diff fails the course pages (`class="ig-list " >` and the like). The DOM is the same, and the student course pages failed it before pass 4 too.
- Gates:
  - G1:
    - w12-enroll 140/140 (submissions and scores rows included; cached due dates compared as offsets);
    - w12-invite 96/96;
    - w12-comingup 20/20;
    - w12-tail 72/72;
    - layout-dashboard `http_diff.sh`: all dashboard cases pass.
  - G2, both modes: courses_spec 11/11 (one stale-element flake in both modes, then 11/11 on rerun); courses_original 27/27; course_index 23/23; add_people 7/7; discussions_overrides 9/9; dashboard recent_activity 10/10; teacher_planner 2/2. courses_api and tabs_api fail the same examples in both modes.
  - G3: Rust served:
    - 36 course homes and 29 `/courses` pages;
    - 8 `enroll_users` and 2 invitation posts;
    - 11 `effective_due_dates` and 14 tabs requests;
    - 3 `course_progress` lists, the ping, and the sis/self user lookups.
  - G4: with the course scope keeping its context names, w12-comingup failed 8 of 20.

## Pass 5
Commits: `548fea46894` (shared `page/nav.rs`, additive), `d79dea1e830` (courses, plus the dashboard fixes: they change a signature `home_html` calls, so they land together), `e6be26b89b0` (gate scripts).
- Dashboard invitation banner now has `authenticity_token` when forgery protection is on. layout-dashboard's `dash_invite_diff` is 4/4.
- Needs-grading count: the badge stays section-filtered, and the screen-reader label uses the all-sections count, like Rails. The course-home fallback for section-limited TAs is gone. w12-comingup is 20/20, with that TA now served by Rust.
- Modules home with no modules is a minijinja template (`templates/courses/modules_home.html`, generated from a Rails capture by `rust/scripts/courses/w12-p5/gen_modules_home.py`), byte-identical for teacher, student, observer and admin.
- Ported from the not-ported list:
  - `enroll_users` re-adds that change or reactivate an enrollment.
  - Custom course roles on the settings page.
  - K-5 subject tabs and the settings tool tab.
  - Offer with invited enrollments (`invite_uninvited_students`).
  - The courses#index create button.
  - Roster pages: role counts use `current_users`, CONTEXTS follows `load_all_contexts`, and the 401 page is ported.
  - `copy_course` `date_shift_options`.
  - The license banner.
  - courses#show under a non-default root account. Its other reads use the domain root, as in Rails.
- G1: w12-p5 56/56, enroll 180/180, invite 96/96, comingup 20/20, tail 72/72, w10-roster 8/8, roster_user 16/16, w9-home 17/17 (including two courses under another root), w11-home 11/11, w10-copy 8/8, w8-settings 12/12.
- G2, Rust mode: courses 11, courses_original 27, course_index 23, course_settings 58, people 75, people_settings 20, add_people 7, k5 course dashboard teacher 31 and student 24, dashboard 36, dashboard_todo 9, dashboard_teacher 16: 0 failures after two `fixDialogButtons` flake reruns. courses_api (16 failures) and tabs_api (2 failures) fail on exactly the same examples in external mode: Auditors mocks and s3 uploads.
- G3: every w12-p5 check was served by Rust. In the w9-home run, the only courses#show fallbacks were the observer-cookie case and the modules home under another root.
- G4: the build before the roster fix (cs-p5g) failed w10-roster 2 of 8. The build before the wrapper fix (cs-p5h) failed w9-home 8 of 17 on the `#wizard_box` depth.
- Still not ported:
  - `Course#reset_content`: a new Course saved through every create callback, sections, enrollments and favorites moved, and an Auditors record. That is its own port.
  - The modules home under another root: it goes through `modules::html_views::index_build`, which still loads with `CourseShell::load` (modules area).

## Pass 6
Commits: `c1175a39e96` (shared `page/csp.rs`, additive), `5215df2455c` (shared `modules/html_views.rs`), `562aef96a8b` (courses), `cada726c19c` (gate scripts).
- Modules home under another root: `index_build` (context_modules#index and the classic course-home modules) loads with `any_root`. The only read Rails makes off the course's own root is CSP (`csp_enabled?` reads `csp_context.root_account`). The new `page::csp::other_root_course_env` builds `ENV.csp` from that root's `javascript_csp`, on top of `course_policy_with_flag`. courses#show uses it too: before this pass it was missing `ENV.csp` for a CSP root outside the domain. Same-root output is unchanged.
- `reset_content`, API and HTML (`POST /courses/:id/reset`, which redirects to the new course's settings):
  - The old course's first save clears its SIS ids, self-enrollment and (without `reset_uuid_on_course_reset`) uuid.
  - The new course is built with one `INSERT ... SELECT` of every non-exempt column, plus `default_view` modules, a recomputed `allow_student_wiki_edits`, and claimed or created depending on admins.
  - Then the default post policy and course account associations are written, and sections (with no touch), enrollments and favorites move.
  - The old course is deleted with `replacement_course_id`, the enrollment users are touched, and the `reset_from` and `reset_to` audit records are written.
  - These fall back, because a create callback would rewrite copied columns or run more code: a course template in the account chain, a course profile, self-enrollment on, percent weighting, horizon courses, names or course codes that `assert_defaults` would change, unknown licenses, `course_format`, `stuck_sis_fields` without `workflow_state`, a root account that is site admin, and the RQD, default-discussion and horizon flags.
- G1:
  - New `w12-reset` 7/7: API admin, teacher, 401, blueprint 400, `reset_uuid` off, no admins, and HTML. It compares the response and every row written, and reset jobs match.
  - w9-home 25/25, adding the modules index under another root and a CSP root's course home and modules (both servers return the same `ENV.csp`).
  - w12-p5 56/56, enroll 180/180, invite 96/96, comingup 20/20, tail 72/72, roster 8/8, roster_user 16/16, w11-home 11/11, copy 8/8, settings 12/12.
  - layout-dashboard's full diff 56/56.
  - Modules scripts: `modules/html_diff` 95/108, `modules/http_diff` reads 232/240 and writes 51/51, and `modules-html` 18/22 and 0/1. These are the same failing examples as the pass 5 binary (cs-p5i), which has none of this pass's changes: progressions, `assignment_info` and `estimated_duration_info` ordering. modules-tail 24/24.
- G2, Rust mode: courses 11, courses_original 27, course_settings 58 (2 failures passed on rerun in both modes), people 75, context_modules 50, teacher 69, teacher_homepage 13, observer 4, progressions 21, dashboard 36, admin_tools 40. courses_api's 16 failures are the same examples as external mode, including the Auditors mock in its reset_content example. The one context_modules_teacher failure (checkpoint due-date hover) fails in external mode too.
- G3: every `w12-reset` case and every other-root w9-home case was served by Rust. The only courses#show fallbacks in the w9-home run were the observer-cookie case and the logged-out page.
- G4: a build whose reset stamped moved favorites an hour early failed `w12-reset` 3 of 7, on `favorites` alone.
- Gate scripts: the modules scripts leave the slot DB with `Account.default` equal to site admin, which makes Rails' `validate_not_on_siteadmin` refuse the reset. `w12-reset` now truncates, restarts Rails and reseeds before it runs.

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
None of these is a real blocker.
- `reset_content` cases listed in Pass 6 as fallbacks (course templates, profiles, self-enrollment, percent weighting, horizon, the create-callback flags).
- Course homes with LTI tools, and indexed-course `:description`.

## Cost
| Start-end (UTC) | Rust lines (crates) | Shared-layer commits | Slowdowns |
|---|---|---|---|
| 2026-11-27 15:35Z to 2026-11-28 21:50Z | +5300 / -1250 | `69e3550c7f2`, `f03f909029c`, `43bdf8c7865`, `435598b7ced`, `3d7404b4c7c`, `730bc3959be` | 6-slot cargo limiter with 20+ builds queued (25-40 min per release build); stale copies of my files left in the shared checkout by other workers; a commit lost when another worker held the lock from a worktree (re-landed by the coordinator); `fixDialogButtons` flakes under load |
