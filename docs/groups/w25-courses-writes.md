# Wave 25: courses writes and enrollments

Area: `routes/courses/writes.rs`, `routes/courses/extra_actions.rs` and
`routes/enrollments*`. Slot 3. Gate kit: `rust/scripts/w25-courses-writes`
(`run.sh all` for gate 1, `gate2.sh` for gate 2).

`Fallback(` sites in the area: 51 at c920e64973f, 31 now.

| file | before | after |
|---|---|---|
| courses/writes.rs | 20 | 13 |
| courses/extra_actions.rs | 20 | 11 |
| enrollments.rs | 1 | 1 |
| enrollments/api.rs | 4 | 3 |
| enrollments/callbacks.rs | 2 | 0 |
| enrollments/sections.rs | 2 | 2 |
| enrollments/terms.rs | 2 | 1 |

## What changed

- 042b70fa878 courses: port enrollment side effects and writes (all code, plus the gate kit).

Shared pieces other areas can call:

- `assignments::overrides::destroy_override_rows` (now `pub(crate)`, with a
  `lead` argument): `AssignmentOverride#destroy`'s rows.
  `RELOADED_DESTROY_LEAD` is the attribute order when a model callback
  loads and destroys the override.
- `enrollments::callbacks::after_enrollment_saved_opts`: the save
  callbacks with the due date recompute suspended
  (`Enrollment.suspend_callbacks(:set_update_cached_due_dates)`).
- `courses::writes::remove_pacing_overrides_inline`:
  `CoursePacing::RemoveOverridesService` in test mode. The courses-home
  worker's `settings.rs` pacing site can reuse it.
- `enrollments_store::create_default_section` now sticks `course_id,name`
  and adds the section's course account associations, as Rails does.
- `enrollments_store::restore_submissions_and_scores`.

Ported:

- Enrollment callbacks: destroying the last student of an ADHOC override
  destroys the override (`destroy_if_empty_set`), then recomputes due
  dates. Removing a teacher or TA clears them as final grader, with the
  assignment version.
- `courses#update`:
  - Turning off course paces removes the pacing overrides inline,
    including the already-deleted ones' assignment touch and smart alert.
  - Conditional release on or off. The production disable enqueues
    `release_mastery_paths_content_in_course`.
  - Syllabus bodies that `process_incoming_html_content` rewrites (NUL,
    media iframes), on update and create. The create audit puts
    `account_id` before `syllabus_body`.
  - A date change that expires temporary enrollments.
  - `account_id` and `root_account_id` that Rails ignores: no
    `manage_courses_admin`, sticky, the same account, or a missing account
    (404).
- `courses#destroy`: delete rebuilds user account associations; conclude
  with enrollments soft-deletes current appointment participants.
- Term date changes that expire temporary enrollments.
- `enroll_users`:
  - user lists, including new users, and a course with no default section.
  - a student view user (returned unsaved).
  - reused enrollments: state changes, reactivation, cross-listed moves.
  - the save side effects.
- `enrollment_invitation`: no pending enrollment, and a non-text referer.
- `student_view`: an existing test student gets an enrollment in each
  active section that lacks one, with the save callbacks (copied scores).
- `reset_test_student`: a session that is the fake student itself gets
  401; another course's test student resets this course's.
- `enrollments#create` restoring a deleted student enrollment as completed
  restores its deleted submissions and scores.
- `unenroll` and `conclude_user` render times in the request's zone.
  Before, the times were UTC; w24 gated them only with a UTC teacher.

## Gates

- Gate 1: `SLOT=3 rust/scripts/w25-courses-writes/run.sh all` gave 42 of
  42 identical (HTTP and the full DB row diff), all 42 served by Rust.
  That includes refused and logged-in-as-the-wrong-user cases.
- Gate 2: both modes, check-suite examples, 0 regressions:
  courses_api 427, enrollments_api 221, sections_api 79, terms_api 47,
  student_view_toggle 7, temporary_enrollment 5, new_enrollment_ui 2.
- Gate 4: the mutation that leaves `final_grader_id` set
  (`clear_final_grader`) failed gate 1 as expected: the assignment row and
  its version differ.
- write-safety `check.py`: nothing flagged in the area.

## What is left

| site | why | owner |
|---|---|---|
| writes.rs `account_id` | a real account move: role remap, course and user account associations, LTI context control paths, access recalculation | courses-writes next wave |
| writes.rs `root_account_id` | a site admin moving a course between roots | courses-writes next wave |
| writes.rs `conditional_release` | turning it off in test mode with mastery-path-only items (the inline release job) | courses-writes / conditional release |
| writes.rs syllabus version ×4 | simply_versioned YAML for other fields, other states, dates, tab configuration and attachments: each needs its Rails attribute order | courses-writes |
| writes.rs default wiki page roles | blueprint pages, page versions, renamed titles, CR page assignments | wiki pages |
| writes.rs homeroom sync | `Progress` + `sync_homeroom_participation` job | courses-writes |
| writes.rs mixed event and fields | `process_event` saves partway through the update | courses-writes |
| writes.rs csp save then failed save | a save, then a failed one | courses-writes |
| writes.rs offer notifications, future-dated offer | notifications | notifications (slot 11) |
| extra_actions.rs copy_course shift and remove dates | Rails' migration save fails; needs an empirical gate | courses-writes |
| extra_actions.rs enroll_users invitation notifications | notifications | notifications (slot 11) |
| extra_actions.rs create test student ×2, role missing ×2 | no encryption key or no built-in role: configuration guards | none (keep) |
| extra_actions.rs student view multi-section, reset ×3 | an enrollment that needs `enroll_user`'s reuse path; resetting a test student with more than a blank history or no test student yet | courses-writes |
| extra_actions.rs roster_user_services | the services template | users |
| enrollments.rs path format suffix, terms.rs web format suffix | Rails' answer differs per route and format; needs per-route gating | enrollments |
| sections.rs root account locale | a non-English root account locale | i18n |
| sections.rs section destroy with enrollments/overrides/filters | `assignment_overrides.each(&:destroy)` also re-saves deleted overrides (touch, smart alerts); gradebook filter YAML | enrollments |
| api.rs enroll_user notify, self enrollment accepted | notifications | notifications (slot 11) |
| api.rs create_self_enrollment new pseudonym | a new login for self enrollment | auth |
