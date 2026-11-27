# Wave 12 graphql-reads (slot 15)

## Cost
| Start (UTC) | End (UTC) | Rust lines added | Commits | Shared-layer | Blockers |
| --- | --- | --- | --- | --- | --- |
| 2026-11-27 15:30 | 2026-11-27 21:20 | ~1,900 (`ops_reads.rs`, `graphql_reads.rs`) | `c0e15b617da`, `192d8204958`, `0495ab94f2f`, `34e7892d758`, `b9646e63555`, `e6345245dbe` | `c0e15b617da`: 3 stat helpers in `ops_dashboard.rs` and `avatar_url_for_user` in `ops_wave6.rs` made `pub(super)`, no behavior change | 16-minute release builds, build-slot queue |

## Ported (cp11 requests moved: 71)
- `GetAssignments` (32/32): grade summary for the student or their observer. Teacher views, overrides, rubrics, LTI processors, checkpoints, moderated/anonymous fall back.
- `GetEducatorContentQuality` (11/11): the field doesn't exist in this schema; Rust returns Rails' `undefinedField` error with the same location.
- `StudentContextCard` (10/10): wave 11 WIP, fixed: `short_name` falls back to `name` like `User#short_name`.
- `GetStudentAssignment` (16/18): own submission; date and prerequisite locks, descriptions via `user_content::rewrite`. Peer review assignments fall back (2).
- `GetProgressOverview` (2/9).

## Gates
1. HTTP parity (`rust/scripts/graphql-reads/gate1.sh`): GetAssignments 7/7, GetProgressOverview 7/7, StudentContextCard 4/4, GetEducatorContentQuality 2/2, GetStudentAssignment 6/6; each includes a refused user.
2. Check suite: 241/241 (15 files) and 27/27 (3 files) in rust mode, same as external. `admin_avatars_spec` had 1 external-only JS-error failure.
3. Served by Rust: 55 + 16 rust; fallbacks: 7 `GetProgressOverview course id count`, 2 `GetStudentAssignment assignment kind`.
4. Negative control: `GetAssignments` returned no nodes -> Gate 1 3/7, `student_grades_page_observer_spec` 2 and `arrange_by_spec` 1 failures; reverted.

## Blockers (real)
- `GetAccountNotificationPreferences` (10): `NotificationPolicy.find_all_for` lists `notification_policies` and `Notification.all` with no ORDER BY.
- `GetProgressOverview` multi-course (7): `Course.where(id: ids)` with no ORDER BY.
- `getCoursePeopleQuery` asc tie (4): existing nondeterministic-order fallback.

## Left undone (not blockers; leftovers in `/scratch/wave12-leftovers/graphql-reads/`)
`GetStudentAssignmentWithReviewerSubmission` (13, peer review assessments), `SearchOutcomeAlignmentsQuery` (6, port the loader SQL; dedupe only safe without ties), `GetRecipientsObservers` (5), `ViewableSubmissionsQuery` (5), `GetCourseAlignmentStatsQuery` (4), and the 1-3 request tail in `graphql-proxied.txt`. Captured real query documents are in `leftovers/docs/`.
