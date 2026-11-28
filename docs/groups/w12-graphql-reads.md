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

## Continuation (second pass, same slot)
| Commit | Target | cp11 moved | Gate 1 | Gate 2 (rust = external) | Gate 3 |
| --- | --- | --- | --- | --- | --- |
| `44b920cdbc7` | shared: rubric parser + RQD check `pub(super)` (ops_grading) | - | - | - | - |
| `3ab64d2aefa` | `GetStudentAssignmentWithReviewerSubmission` + 2 peer-review `GetStudentAssignment` | 9 + 2 | 4/4 (+6/6 plain) | 36/36 (4 files) | 18/18 plain, 9/13 reviewer |
| `a64fa1f464d` | shared: `authorize_outcome_group_read` `pub(super)` | - | - | - | - |
| `012bbb24665` | `SearchOutcomeAlignmentsQuery`, `GetCourseAlignmentStatsQuery` | 6 + 4 | 5/5, 4/4 | 18/18 | 10/10 |
| `44c4b19b3b5` | shared: inbox `normalize_recipients` `pub(crate)` | - | - | - | - |
| `9a9635a4954` | `GetRecipientsObservers` | 5 | 5/5 | 30/30 | 5/5 |
| `2d7b3e69a5c` | shared: `inbox_user_json` `pub(super)` | - | - | - | - |
| `ef113519e43` | `ViewableSubmissionsQuery` (ports `PatchedArrayConnection` cursors) | 5 | 5/5 | 2/2 | 5/5 |
| `07f774cedcd` | `GetExternalToolsQuery`, courses with no tools | 0 | 3/3 | 21/21 | 0/1 (spec course has tools) |

Second pass moved 31 more cp11 requests (102 total). Reviewer fallbacks left: several assigned assessments (no ORDER BY, blocker) and an unreadable submission.

## Remaining (not blockers, not done)
- `GetDiscussionQuery` student overrides (3) and message user_content (1); `GradebookStudentQuery`/`GradebookAssignmentsQuery` grading periods (2+2) and moderated cases (1+2+1); section-limited `GetCourseQuery` and `Selective_Release_GetStudentsQuery` (2+2).
- `GetExternalToolsQuery` with tools (1, needs `Lti::ContextToolFinder`), `GetMentionableUsers` (1), `GetInboxSubmissionComments` (1), `IntrospectionQuery` (1, whole-schema dump), `GetTotalRecipients` differentiation tags (1), LTI asset processor cases (1+1).
- `SpeedGraderLegacy_CommentBankItemsCount`: unauthenticated browser POST (2, Rails redirect and session) and other-user node (1, needs `legacyNode(User)` visibility).
- Mutations in `graphql-proxied.txt` belong to slot 4.
Captured documents for these are in `/scratch/wave12-leftovers/graphql-reads/docs/`.
