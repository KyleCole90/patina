# w32 graphql-public

Goal: GraphQL for viewers outside a course. Anonymous viewers of a public
course (`is_public`) and signed-in non-members of a course public to them
(`is_public_to_auth_users`) should get Rails' answer for every field under
`course`. Before this, a readable course root answered only its scalars.
Any connection or object below it went to a persisted document's
projection or got the 500 for unported fields.

## What changed (faf4e76ac85)

`exec/roots/course.rs` is a field executor for the children of a readable
`course` root (`course(id:)`, `course(sisId:)`, `legacyNode`, `node`). The
root's read check still runs first. A private course answers `null` for
these viewers whatever the selection.

| Course field | anonymous, public course | signed-in non-member | how |
|---|---|---|---|
| `createdAt` `updatedAt` `syllabusBody` `applyGroupWeights` `horizonCourse` `careerLearningLibraryOnly` `gradeStatuses` `allowFinalGradeOverride` `imageUrl` | value | value | course columns, settings and feature flags |
| `sisId` | `null` | `null` | `read_sis`/`manage_sis` |
| `account` `term` `gradingStandard` | object | object | `gradingStandard` is `default_grading_standard \|\| default_instance` (`_id: null`) |
| `outcomeProficiency` `outcomeCalculationMethod` `rootOutcomeGroup` | object | object | the existing outcome resolvers, now with no user for anonymous viewers |
| `permissions` | all `false` | all `false` | `rights_status` per right |
| `submissionStatistics` | zeros | zeros when the viewer has no submissions or observer enrollment here | |
| `moduleProgressionStatistics` | `null` | counts of the viewer's progressions | `CourseModuleProgressionDataLoader` |
| `modulesConnection` | list | list | `modules_visible_to` |
| `assignmentGroups(Connection)` `sectionsConnection` `rubricsConnection` `customGradeStatusesConnection` `gradingPeriodsConnection` `foldersConnection` `externalToolsConnection` | list | list | paging, `edges`, `cursor`, `pageInfo` |
| `postPolicy` `assignmentPostPolicies` `outcomeAlignmentStats` `availableModerators(Count)` `enrollmentsConnection` `usersConnection(Count)` `groupsConnection` | `null` | `null` | the right each checks. A viewer who has it keeps the unported 500 |
| `groupSets(Connection)` `submissionsConnection` | empty | empty | same |
| `relevantGradingPeriodGroup` | `null` when the course has none | same | |
| `assignmentsConnection` | 500 `NoMethodError` `undefined method 'id' for nil` | list | signed in: the module picker's `course_assignment_rows` |
| `discussionsConnection` `pagesConnection` `quizzesConnection` | 500 `NoMethodError` `undefined method 'can_current_user_view_as_user' for nil` | list | signed in: `course_topics`, `course_pages`, `course_quiz_items` |
| `filesConnection` | 500, the same `NoMethodError` | 500 `ActiveRecord::StatementInvalid` | see below |
| `courseNickname` | 500 `NoMethodError` (`course_nickname`) | the viewer's nickname | |
| `activityStream` | 500 `NoMethodError` (`shard`) | `summary: []` when the viewer has no stream items here | |
| `dashboardCard` | 500 `NoMethodError` (`association`) | unported | |
| `settings` | unported | unported | |

Other changes:

- `ops_modules.rs`: the list half of the module picker resolvers
  (`GetPagesQuery`, `GetDiscussionsQuery`, `GetQuizzesQuery`,
  `GetAssignmentsQuery`) is now its own function. The picker documents
  and the executor above call the same code. These functions are Rails'
  `*_scope` for a signed-in viewer looking at their own items, and Rails
  serves both from the same interface.
- Term `sisId`, folder `canUpload` and the inherited outcome settings
  passed `Some(UserId(0))` for an anonymous viewer. They now pass no user,
  as graphql-tail-2 did for the other root checks.
- `filesConnection` for a viewer without `read_as_admin`:
  `FilesConnectionInterface#files_scope` filters on `attachments.visibility`.
  Canvas has no such column, so Postgres rejects the query for every
  non-admin viewer. Rust answers the same 500. Its `ErrorReport` carries
  Rails' class and message, including libpq's excerpt of the statement
  (`LINE 1: ...= 1 AND attachments.context_type = 'Course') AND
  (attachment...`, 50 columns before the error and 10 after).
- `w30/probe.py` masks the parts of an `ErrorReport` row that belong to the
  process, not the request: `backtrace` (Rust has no Ruby backtrace), and
  `pid`, `hostname` and the `Mime::Type` `hash` in `data`. A 500 case now
  compares the class, message, URL, user and request environment.

Part 3 of the brief (`assignmentsConnection` on a public course, no user):
the classes and messages now match. Both servers write `NoMethodError` /
`undefined method 'id' for nil`, from
`can_current_user_read_given_user_submissions`. The new probe mask makes
`anon-public-course-deep` identical.

## Gates

Slot 6, `w30/probe.py`: Rails vs Rust from one restored snapshot, comparing
status, body and every public table. Before is w32 graphql-tail-2's final
result.

| Case file | before | after |
|---|---|---|
| w32/public (new, 240 cases) | 6/150 on the first 150 cases | 235/240 |
| w32/anon | 77/78 | 78/78 |
| w32/adhoc2 | 17/17 | 17/17 |
| w32/adhoc | 47/47 | 47/47 |
| w32/sweep | 59/59 | 59/59 |
| w30 replay (6 files) | 335/335 | 335/335 |
| w30/teacher | 127/127 | 127/127 |
| w31/gradebook, dashboard | 154/154 | 154/154 |
| w31/b_meta | 62/62 | 62/62 |
| w31/b_rubrics, b_outcomes, b_admin, b_peer, b_student, b_widget | 821/821 | 821/821 |
| w31/b_grading | 357/357 | 357/357 |
| w31a/disc_reads, modules, notif | 762/762 | 762/762 |
| w31a/disc_writes | 152/156 | 156/156 |
| w31a/inbox | 260/270 | 267/270 |
| w32/avatars_b | 5/5 | 5/5 |
| w32/avatars_d | 2/4 | 4/4 |

`cargo test -p canvas-web-graphql --lib` passes (54, with `GQL_DOCS`).
`rust/scripts/write-safety/check.py` reports 0 fallbacks after a write.

The 5 public diffs left are `settings` for both viewer kinds (3 cases) and
`dashboardCard` for signed-in non-members (2 cases). Both still give the
unported 500 (see Left). The disc_writes, inbox and avatars_d rows that
graphql-tail-2 listed as `notification_policies` differences matched in
this run. inbox's 3 left are the `createConversation` participant order
cases.

`public.py` covers each Course field for anonymous viewers of a public
course and signed-in outsiders of a public and a public-to-auth course. It
also covers `edges`/`pageInfo`/`first`/`after` shapes, nested node fields,
several fields in one document, a raise in the middle of a selection,
`legacyNode` with variables, a private course, and student and teacher
controls. Its `*-content` cases seed a wiki with a published and an
unpublished page, two quizzes and a module progression.

G4: I built a mutant that skips the anonymous `nil_user_method` raise.
The anonymous public-course subset went from 73/74 to 59/74: 14 fields that
Rails 500s on answered with data. The clean binary's one other diff in that
subset is `settings`. A second clean run also showed two cases whose
`ErrorReport` `request_id` happened to be a uuid that Psych single-quotes.
My base predates 0c16aeaac8b (yaml-emitter), which fixes that emitter
quoting and the probe's uuid mask.

## Left

- `settings` (`CourseSettingsType`): several fields are account-inherited
  settings (`lock_all_announcements`, `usage_rights_required`,
  `restrict_student_past_view`, with `locked`). The resolver for those is
  crate-private in web-courses (`settings.rs` `course_inherited_bool`,
  `resolve_inherited_str`). Porting the field means moving it to web-core,
  not copying it.
- `dashboardCard` for a signed-in viewer reads their nickname, colors,
  position and card fields. `activityStream` for a viewer with stream items
  in the course needs `ActivityStreamSummaryLoader`'s counts. Both still give
  the unported 500.
- A viewer holding a right that one of the `nil` fields checks (a teacher's
  `postPolicy`, a student's `usersConnection`) still gets the unported 500.
  So do `filesConnection` with `read_as_admin`, `imageUrl` with an uploaded
  `image_id` (signed URL), a course without a root outcome group (Rails
  creates one on read), and a non-null `relevantGradingPeriodGroup`.
- Connection `filter`/`id`/`includeNonCollaborative` arguments, and node
  fields beyond the ones listed in `course.rs` `node_supported`, are not
  planned here. Such a document keeps going through projection or gets the
  500.
