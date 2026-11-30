# Wave 14: courses-groups-calendar (slot 10)

Moved 13 cp13 requests (9 fallback reasons, none left in G3) in 6 commits, plus a coordinator-requested enrollment fix and settings form parity. Gate scripts: `rust/scripts/courses-groups/w14-*`.

## Commits (cp13 requests moved)
- `4d5ec958b5f`: batch_update `sis_course_id:` ids (3), syllabus version with the summary box (2; the version's attribute order follows the course state), homeroom fields on the settings form (2) and in update_settings (1), the conclude grading scheme snapshot (1), course_color kept as typed. G1: batch 5/5, syllabus 10/10, homeroom 4/4, settings-api 4/4, conclude 2/2.
- `0beaa51c41a`: prior users rows (1); the page and its 401 drop the head/foot js_env like Rails. G1 prior 4/4.
- `03aaf307409`: diff tag members recompute SLM for override assignments (1); a hidden External Collaborations tab redirects with the disabled flash (1). G1 difftag 3/3, lti-collab 3/3.
- `8ed4b468e70`: calendars#show with BigBlueButton/Wimba conference types (1); `current_context` moves to the base js_env keys (it differed with or without a plugin). Makes `collab_conf_html` `pub(crate)`. G1 cal-conf 6/6.
- `eca8eac88fd` (coordinator, graphql's report): GraphQL Accept/RejectEnrollmentInvitation now share the REST writes, so `enrollment_states` and the user touch match Rails. Touches graphql's `ops_wave6.rs`. G1 enroll-accept 6/6.
- `2b322aa8aa7`: the course settings form now saves like Rails (it was served with drift): `default_wiki_editing_roles`, `course_grading_standard_enabled`, `""` restrict dates as nil, false settings over missing keys, `allow_student_wiki_edits` from `assert_defaults`, `Auditors::Course.remove_empty_changes`. G1 settings-form 6/6; settings-api now compares whole audits, 4/4.

Allowed differences: batch_update's job lists sis-resolved courses in heap order (Rails plucks without ORDER BY), compared as a set; JSON and audit key order are not compared.

## Gates 2-4
- G2 rust mode: courses_api 427/427, syllabus_teacher 9/9, k5_course_dashboard_teacher 30/30, people 75/75, groups_api 117/117, collaborations_student 4/4, course_settings 54 (fixDialogButtons JS flakes, passed on rerun), calendar2 general 15, student 8, other_calendars 19, agenda 26 (4 Selenium URI errors, passed on rerun), week 15, month 48, big_blue_button 17/17, dashboard_enrollment_state 12/12, enrollments_api 221/221. External: the same files pass, except course_settings :812 (link validator harness, see w13) and :726.
- G3: 1560 served / 17 proxied in the courses run, 3652 / 9 in the calendar run; no proxied request had one of my reasons.
- G4: dropping the resolved sis ids failed exactly courses_api :2434, :2442 and :2468.

## Real blockers and cross-area items
- Collaborations create/update (6, incl. unregistered POSTs): the specs stub Google Drive in their own process; both servers call Google (422/500).
- `role not found` (1): BadRequest writes an ErrorReport with a Ruby backtrace. `not authorized` (2) is `accessibility.rs` (files-eportfolios).
- Appointment group groups without ORDER BY (5), assign_unassigned shuffle (8), BBB API/long_running/create calendar_event/conferences page (8): as w13.
- Calendar broadcast (5), UserList invite (3), conference invitation (2), sync distribution (1): notification callers, discussions-notifications' row.
- activity_stream checkpoint (1): ported and archived; the only diff is `discussion_topic.can_group`, because `discussions_store::assignment_ids_with_submissions` counts graded submissions with no `submission_type` (Rails: `having_submission`). That's the discussions serializer.
- `become_user_id` (1): `load_user`'s masquerade redirect, auth.rs (page-shell). `reset_test_student` (1): needs `User#remove_from_root_account`'s cascade (accounts has the same item). roster own profile (1): needs users' `profile_show_own` split out.

| Start-end (UTC) | Ruby lines | Rust lines (crates) | Shared-layer changes | Slowed by |
|---|---|---|---|---|
| 11-30 08:25Z to 16:50Z | courses 14,775 + groups-collab 7,567 + calendar 6,755 + dashboard 3,781 + enrollments 3,136 | +542 / -149 (scripts +1084) | graphql `ops_wave6.rs` (eca8eac88fd), `collab_conf_html` visibility | a debug build crashed the --rm Rust container on k5 pages (release builds of ~15 min after that); a gate run during a spec run broke the slot DB once |
