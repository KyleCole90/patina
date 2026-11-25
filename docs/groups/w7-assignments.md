# Wave 7 worker: assignments (slot 7)

Window: 2026-11-25 20:29 to ~21:40 UTC, from HEAD 107046b85ad.

## Done
| Target | cp6 requests | Commit |
|---|---:|---|
| `assignment_groups master_course_status` | 21 | assignments: serve master_course_status in Rust |
| `assignments_api master_course_status` | 1 | same commit |

Shared change (own commit, "serializers: blueprint child prefix is mastercourse_"):
`crates/serializers/src/assignment.rs` checked child content for `master_course_`,
but Rails' `MasterCourses::MIGRATION_ID_PREFIX` is `mastercourse_`. No caller set
`master_course_status` before, so the fix changes no served output elsewhere.

## Gates
1. `rust/scripts/assignments/run_blueprint.sh` (master, child, plain course x
   teacher, student, TA, anonymous; 5 URLs each): 60 of 60 identical.
2. Check-suite ids, both modes, same results: coursepaces_mastercourses 7/7,
   blueprint_lock 9/9, blueprint_assignments 14/14, conditional_release 14/14.
3. Rust log during gates 1-2: 97 of 97 assignment(_groups) index requests
   `served="rust"`, 0 `master_course_status` fallbacks.
4. Negative control not run (timebox).

## Security
Rails only emits restriction data with `read_as_admin` (plus a granular
manage-assignments right on assignment_groups); Rust checks the same rights.
Student and anonymous requests are in gate 1.

## Left (cp6 counts)
`assignments#show classic student view` (70), `assignment_json discussion_topic
sub_assignment` (56), `assignment complex param` (53, ~20 sub-cases),
`assignments#syllabus html view` (24), `#show active rubric association` (24),
`#create web active_model as_json` (17), `#edit module overrides` (16),
`#show locked` (16), smaller `#show`/`#edit` variants, unregistered
`POST /courses/:id/assignments/:id/submissions/:id` (30, submissions-writes).
`date_details.rs` also checks `master_course_` but sits behind the
`date_details blueprint child course` fallback; left alone.
Untracked templates `templates/assignments/{show_locked,show_student,
submission_sidebar,syllabus,syllabus_right_side}.html` predate this wave
(wave 6 leftovers, unreferenced); not touched.
