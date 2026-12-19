# w32 graphql-course-fields

Goal: every `Course` field below a readable `course` root answers as
Rails does for every viewer role (student, teacher, TA, observer,
designer, admin), not only for the outsiders graphql-public covered.
Before this, a viewer who held the right a field checks got the 500 for
unported fields, and `settings` and `dashboardCard` were unported for
everyone.

## What changed (3a09d3729b4)

`exec/roots/course.rs` (graphql-public's executor) now answers:

| Course field | who it opened for | how |
|---|---|---|
| `settings` | every reader | `course_settings_json` (inherited and locked account settings included). That resolver moves from web-courses to `web-core/src/routes/courses/settings.rs` (`build_course_settings_json` and its helpers). REST `GET /courses/:id/settings` and GraphQL call the same function. GraphQL-only fields: `friendlyName` reads `alt_name` (the `CourseSettingsType` field doesn't check elementary), `restrictQuantitativeData` maps `"true"`/`"false"` strings, and `show*OnlyModuleId` and the `ID` fields return strings |
| `postPolicy`, `assignmentPostPolicies` | `manage_grades` | `default_post_policy`, `assignment_post_policies` |
| `outcomeAlignmentStats` | `manage_outcomes` | `ops_reads::course_alignment_stats` (taken out of `GetCourseAlignmentStatsQuery`) |
| `availableModerators(Count)` | `manage_assignments_*` | `participating_instructors.distinct`, filtered by each user's `select_final_grade` |
| `enrollmentsConnection` | roster rights | `apply_enrollment_visibility` (`helpers::EnrollmentVisibility`) over `all_enrollments`, plus `filter {states types userIds associatedUserIds}`. `filter: null` raises Rails' `undefined method '[]' for nil` |
| `usersConnection(Count)` | roster rights | `UserSearch.scope_for` via `graphql_people::query_course_people_users`. The section-limit part of `ops_people` is now `section_limits`, used by both |
| `groupsConnection` | `read_roster` | `active_groups` by group set, then group (collation key, id) |
| `groupSets(Connection)` | `manage_groups_*` | collaborative sets. Tags only: `[]`, as Rails gives without `includeNonCollaborative` |
| `submissionsConnection` | grade rights | `CourseVisibleStudentUserIdsLoader` / own id / none, then Rails' statement with literals inlined, plus `filter {states}` and `studentIds` |
| `submissionStatistics` | viewers with work | `ops_extra::course_submission_counts` (taken out of `GetCourseStudentQuery`, observer cookie included): `missingSubmissionsCount`, `submissionsDueThisWeekCount` |
| `activityStream` | viewers with stream items | `ops_w31_gradebook::dashboard::course_summary` |
| `dashboardCard` | signed-in readers | `shortName` (`nickname_for`: elementary `alt_name`, nickname, name), `originalName`, `longName`, `courseCode`, `assetString`, `href`, `isHomeroom`, `published`, `isFavorited` |
| `filesConnection` | `read_as_admin` | `attachments.not_deleted` by id. Other viewers keep the `attachments.visibility` StatementInvalid |
| `imageUrl` | uploaded image | `Attachment.active` by `image_id` → `attachment_public_url` |
| `rootOutcomeGroup` | course with no root group | `find_or_create_root_outcome_group` (the same write Rails makes, idempotent on a rerun), then the group |
| `relevantGradingPeriodGroup` | non-null | `_id id title weighted displayTotals` |

A rights holder's list renders `_id`, `id`, `__typename` and one or two
fields per node kind (`rendered` in `course.rs`). If a non-empty list
selects another node field, that field still gets the unported 500.
Before this change the same selection got the 500 whatever the list held.

Harness: `w32/public.py` and `w31/b_grading.py` now CLUSTER `enrollments`
and `submissions`, as `w31/gradebook.py` already did. Rails reads both
unordered (`submissionsConnection`, `post_submissions`' `submission_ids`).
Once public.py's CLUSTER had rewritten `submissions`, the base binary
failed 3 `post-grades-*` cases on heap order too. The CLUSTER fixes that
at the harness.

## Gates

Slot 6, `w30/probe.py`: Rails vs Rust from one restored snapshot,
comparing status, body and every public table (`error_reports` included).
"Before" is graphql-public's final result.

| Case file | before | after |
|---|---|---|
| w32/public (240 → 694 cases) | 235/240 | 694/694 |
| — role × field sweep (6 roles × 50 fields, new) | 240/300 on the base binary | 300/300 |
| w32/anon | 78/78 | 78/78 |
| w32/adhoc2, adhoc | 17/17, 47/47 | 17/17, 47/47 |
| w32/sweep | 59/59 | 59/59 |
| w30 replay (6 files) + w30/teacher | 335/335 + 127/127 | 335/335 + 127/127 |
| w31/gradebook, dashboard | 154/154 | 153/154 (gq-gp: identical on rerun, see below) |
| w31/b_meta | 62/62 | 62/62 |
| w31/b_rubrics, b_outcomes, b_admin, b_peer, b_student, b_widget | 821/821 | 821/821 |
| w31/b_grading | 357/357 | 357/357 (with the CLUSTER) |
| w31a/disc_reads, modules, notif | 762/762 | 761/762 (notif course-get-teacher: identical on rerun) |
| w31a/disc_writes | 156/156 | 156/156 |
| w31a/inbox | 267/270 | 268/270 |
| w32/avatars_b, avatars_d | 5/5, 4/4 | 5/5, 4/4 |

The two rerun-only cases are documents this change doesn't touch
(`GradebookQuery` submission grade order, notification policy order).
Each matched when replayed alone on the same binary.

New public cases: every field for every role. A designer is seeded
(enrollment plus `enrollment_states`). Then `rich-*` per role and for an
outsider: files, an uploaded image, a course with its root group deleted,
a grading period group, all settings fields with locked and unlocked
inherited account settings and a K5 `alt_name`, all card fields with
favorites, post policies with paging, roster, moderators, groups, stream,
statistics, alignment stats with `improved_outcomes_management`, and
submissions. `filter-*`: enrollment states, types, user ids,
associated ids, `null`, a variable; submission states and `studentIds`.

`cargo test -p canvas-web-graphql --lib`: 54 passed.
`rust/scripts/write-safety/check.py`: 0 fallbacks after a write.

G4: a mutant built with `course_users` always `Full` and `postPolicy`
skipping its `manage_grades` check. On the student subset of public
(75 cases), 5 cases went from identical to different:
`role-student-postPolicy`, `role-student-usersConnection(Count)`,
`rich-student-postpolicy` and `rich-student-roster`. The same run also
caught 2 real v2 bugs, which v3 fixes: `filter: null`, and the
submissions statement's shape, whose row order differed from Rails'.

## Left

- Node fields beyond `rendered` on a rights holder's non-empty list (for
  example a user's `email` or `enrollments`, or a submission's `grade`),
  and beyond `node_supported` on the outsider lists. Both still get the
  unported 500. Each node type is its own port (`UserType`,
  `SubmissionType`, ...). I didn't port them here.
- Arguments not ported: `usersConnection(filter, sort, userIds)` (needs
  type, state and role filters in `query_course_people_users`),
  `groupsConnection` and `groupSets(Connection)`
  `includeNonCollaborative` (tags), submission filters other than
  `states` (sections, dates, peer reviews), and `filesConnection(filter)`.
  These get the 500 for unported fields.
- `submissionStatistics` fields other than missing and due-this-week for a
  viewer with work (`submittedSubmissionsCount`, `submissionsDueCount`,
  the date-range counts).
- `dashboardCard` fields that read the menu enrollment (`subtitle`,
  `enrollmentState`, `enrollmentType`, `observee`), and `links`,
  `position`, `color`, `image`, `term`, `canManage`, `isK5Subject`,
  `useClassicFont`, `canChangeCoursePublishState`.
- `settings.restrictQuantitativeData` stored as anything other than a
  boolean or `"true"`/`"false"`, and `show*OnlyModuleId` stored as a
  non-scalar: unported 500.
