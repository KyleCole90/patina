# w29 graphql-coverage (Opus, slot 1)

## Counts

| | before | after |
|---|---:|---:|
| UI documents (228 extracted, 6 never sent) answered by Rust | 174 of 222 | 180 of 222 |
| UI documents that get a Rust 500 (`NotImplementedError`) where Rails answers | 48 | **42** |
| `Fallback(` sites in `rust/crates/web*` | 0 | 0 |

The inventory is `w29-graphql-coverage-inventory.md`. It lists every document,
the form it is sent in (apollo-client or `executeQuery`), and how Rust answers
it. For each miss it gives the fields that no registered document selects.

## Landed

| SHA | What | Gates |
|---|---|---|
| `0d924c75278` | Inventory tooling: `rust/scripts/graphql/coverage/extract.py` (documents), the `ui_document_coverage` test in `web-graphql` (`exec/roots/coverage.rs`: routes each document through the dispatcher's planning without running it), `inventory.py`, and the inventory | test only (`#[cfg(test)]`); web-graphql lib tests 47/47 |
| `1d071f376de` | Merge identical leaf fields when flattening a document (`exec::merge`) | G1 `coverage/merge.py` 24/24 identical, 24 served by Rust. G2 both modes, same results: `discussion_topic_show` 41 (4 failures in both, the AI summary and nutrition facts examples), `discussions_threaded` 50/50, `assignments_v2/student_comment` 9/9, `assignment_locked` 7/7, `speedgrader_discussion_submissions` 40/40. G4: mutant (no merge) 6/24, every authenticated case Rust 500 |

### The merge fix

apollo-client appends `__typename` to every selection set below the root,
even when a fragment spread in that set already selects it. The Rust
flattener kept both copies, and the direct mutation handlers (`shape`)
refuse a repeated key. So six mutations got Rust 500 where Rails answers 200:
`DeleteDiscussionTopic`, `UpdateSplitScreenViewDeeplyNestedAlert`,
`UpdateRubricAssessmentReadState`, `CreateSubmissionDraft`,
`DeleteSubmissionDraft` and `SetModuleItemCompletion`. The wave 27 probes sent
hand-written documents without the duplicate, so they didn't catch it.
graphql-ruby merges identical fields, and now Rust does too.

## How the inventory finds documents

* Sources: `gql`/`graphql` tagged templates in `ui/` and `packages/`, without
  tests, mocks, stories and READMEs, plus the 6 persisted queries. `app/` and
  `lib/` hold no other documents. Rails executes only `params[:query]` or a
  persisted query.
* Fragments are resolved by name. Constant interpolations are substituted. An
  ENV-flag interpolation produces one document per value.
* Each document is classified in the form its callers send: `useQuery` and
  similar calls are apollo (with `__typename` added), and `executeQuery` is
  plain. When no caller is recognized, both forms must pass.
* Limit: variables are empty. A document that plans only with certain
  variable values would show as a miss, and none of the 42 is of that kind.
  Gate 1 is still the proof.

## Left: 42 documents, by page

None of these is in the check suite, which has had 0 proxied requests since
cp28. Flag states are from `config/feature_flags`. "Default page" means the
page is not behind a hidden flag.

| Page | Documents | Flag | What it needs |
|---|---|---|---|
| Discussion topic page | `updateDiscussionTopic`, `UpdateDiscussionReadState` | default page | The write exists (topic update, read state). The payload selects the full `Discussion` fragment, so after the write the read-side Discussion resolver (`GetDiscussionQuery`) has to answer `discussionTopic`. |
| Discussion topic page, filter by student / SpeedGrader discussion | `GetStudentDiscussionQuery`, `GetDiscussionEntriesByStudentQuery`, `GetSubmissionByAssignmentQuery` | default page | `discussionEntriesConnection(userSearchId)` and `rootEntryPageNumber(perPage)` in this combination |
| Course notification settings | `GetNotificationPreferences`, `UpdateCourseNotificationPreferences` | default page | the `courseId` and `contextType` arguments on `notificationPreferencesEnabled`, `notificationPolicies`, `notificationPolicyOverrides` and `sendScoresInEmails` |
| Direct share, "copy to" | `CourseAndModulePicker_AssignmentsByCourseIdQuery` | default page | `course.assignmentsConnection.nodes{rubricAssociation{_id}}` in this combination |
| Assignments 2 student | `CreateSubmission`, `GetModuleSequence`, `GetStudentAssignmentLoggedOut` | `assignments_2_student` (hidden) | `createSubmission` must answer the full `StudentAssignmentSubmission` fragment, so after the write it runs the read-side submission resolver. Also `Query.moduleItem{next previous}`, and the logged-out assignment document. |
| Assignments 2 teacher, deprecated page | `GetTeacherAssignmentDeprecated`, `GetCourseAssignmentGroups`, `GetCourseModulesDeprecated`, `SearchStudents`, `SetWorkflow`, `SaveAssignment` | `assignments_2_teacher` (hidden) | `updateAssignment` (in the unlanded patch) plus `needsGradingCount`, `submissionsConnection(orderBy)` and others |
| Assignments 2 teacher | `GetTeacherAssignment`, `GetAssignmentForEdit` | `assignments_2_teacher` (hidden) | `moduleItems`, `needsGradingCount`, `submissionsDownloads`, `totalGradedSubmissions`, `totalSubmissions` |
| Default gradebook GraphQL stores | `Gradebook__GetAssignmentGroups`, `__GetAssignments` (39 fields), `__GetEnrollments`, `__GetUsers`, `GetAssignmentRubricAssessments` | `performance_improvements_for_gradebook` (hidden) for the stores | many `Assignment`, `Enrollment` and `User` fields |
| Enhanced individual gradebook | `GradebookQuery`, `GradebookCourseOutcomeMasteryScalesQuery` | opt-in view | `AssignmentGroup.assignmentsConnection(filter)`, `Course.outcomeCalculationMethod` |
| Dashboard cards | `GetDashboardCards`, `GetDashboardActivityStreamSummary` (2 variants each) | `dashboard_graphql_integration` (hidden) | `Course.dashboardCard` (34 fields), `Course.activityStream` |
| Widget dashboard | `GetUserCoursesWithGradesConnection` | widget dashboard (hidden) | `User.enrollmentsConnection(currentOnly)` with grades |
| Outcomes mastery settings | `GetAccount/CourseOutcomeCalculation`, `GetAccount/CourseOutcomeProficiency` | outcome mastery pages | the `_id`, `contextId` and `contextType` read side of the calculation method and proficiency |
| Rubrics | `FeaturesRubricQuery`, `AccountRubricsQuery`, `SharedAccountRubricQuery`, `GetRubricOutcome`, `GetAssignmentRubricSelfAssessmentSettings` | rubric pages (enhanced rubrics) | `Account.rubricsConnection`, `Query.learningOutcome`, `Assignment.canUpdateRubricSelfAssessment` |
| Platform SpeedGrader | `CreateSpeedGraderSubmissionComment` | platform SpeedGrader | `SubmissionComment.draft` and `mediaCommentId` in the payload |
| Learning mastery v2 tray | `GetSubmissionForComments` | LMGB v2 | combination |

**Why they are left:** usage. Claude weekly usage was at 91% from the start of
this session, and Kyle had allowed this wave to go past 90% only if it stayed
economical. I spent the budget on the inventory and on the one fix that affected
default pages (the six mutations above). Each row above needs real resolvers
with Rails parity and its own gate 1, gate 2 and gate 4 cycle. "Hard" is not
the reason.

**Suggested order for a follow-up:** the default-page rows first (discussion
topic, notification settings, direct share), then Assignments 2 student,
including `CreateSubmission`.

**Mechanism:** the two discussion mutations and `CreateSubmission` share one
missing piece, a mutation whose payload object is answered by an existing read
resolver. Build it once:

1. Run the write.
2. Rewrite the payload's object selection as a registered read document over
   that object's id.
3. Answer it through the projection, `projected_answer`.

## The wave 27 unlanded patch

`/scratch/wave27/graphql-docs/w29-unlanded-mutations.patch` is still unlanded.
The inventory shows how much of it the UI would use:

* `updateAssignment`: used only by the deprecated A2 teacher page (hidden flag),
  and that page also needs four reads that are not ported.
* `createSubmission`: the UI document needs the full `StudentAssignmentSubmission`
  fragment, which the patch's payload does not answer (see Mechanism).
* `createAssignment` and `saveRubricAssessment`: no UI document sends them.
  The UI saves rubric assessments over REST.
* `exec/resolve.rs` (the generic resolver that answers null for unknown fields):
  not to be landed, per the brief.

## Notes

* Rerun the inventory with the commands in the inventory's header. It takes
  seconds once the web-graphql test binary is built.
* Logs and probes: `/scratch/wave29/graphql-coverage/` (`g1-merge.log`,
  `g4-merge.log`, `g2-merge/`, `LOG.md`).
* No spec patches.
