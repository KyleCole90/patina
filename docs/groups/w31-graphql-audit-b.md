# w31 graphql-audit-b

Goal: audit the GraphQL documents that graphql-audit-a, graphql-assignments
and graphql-gradebook don't own against Rails, with populated variables,
validation, limits, roles and invalid ids. That covers outcomes, rubrics, the
learning mastery gradebook, the individual gradebook and grade summary, peer
review, account admin, and the widget dashboard. Also check introspection,
depth and complexity limits, malformed queries and persisted-query handling.

## Result

Replay gate, `probe.py` on slot 13 (Rails vs Rust from one snapshot: status,
body, DB rows):

| Case file | Before (be1c10cb9fa) | After |
|---|---|---|
| b_meta (introspection, limits, malformed, persisted) | 30/62 | 57/62 |
| b_rubrics | 117/123 | 122/123 |
| b_outcomes | 176/188 | 188/188 |
| b_admin | 60/60 | 60/60 |
| b_peer | 130/130 | 130/130 |
| b_grading | 323/357 | 345/357 |
| b_student | 190/191 | 191/191 |
| b_widget | 184/200 | 129/129 (graphql-audit-a's 71 cases dropped) |
| total | 1210/1314 | 1222/1240 |

G2, external vs rust, slot 13: outcome_gradebook (54), grading_statuses_settings
(12), assignments_peer_reviews_student (54), student_grades_page (18): 0
failures in either mode. outcome_teacher fails 11/11 in both modes
(`.outcomes-sidebar .outcome-link` not found), so it isn't a Rust issue.

G4: a mutant that rewords one validation message (built with
`gate4.sh`) took b_meta from 57/62 to 54/62. The new diffs are
unknown-field, unknown-root and mutation-unknown.

Unit tests: `validate::` and `ruby_parse::` (5) pass. One checks every
registered document, and with `GQL_DOCS=<docs.json>` all 228 inventory
documents, against static validation. The 4 that fail are Apollo
cache-only documents or an unused mutation, which Rails rejects too.

Commits:

- c1cb88706d1 Answer invalid GraphQL documents like graphql-ruby
- 46933f33b18 Fix GraphQL audit-b diffs against Rails
- 9b0b30bf94f Add the w31 audit-b GraphQL replay cases

Run: `SLOT=13 W30_DIR=<out>/ W=400 python3 rust/scripts/graphql/w30/probe.py
rust/scripts/graphql/w31/b_<file>.py [filter]`. Seed: `w30/seed.rb`, then
`w31/seed_b.rb` (observer, TA, peer-review assignment and assessment
requests, allocation rule, grade statuses, comment bank, outcome subgroups).
`common.py` builds role sweeps, invalid-id variants and empty-variable cases.

## What changed

- Invalid documents. A document no Rust resolver answers used to be a 500,
  and an unparsable one dropped the connection (a panic in variable
  coercion). `ruby_parse.rs` ports graphql-ruby 2.5's lexer and parser,
  including messages, locations and the token limit. `validate.rs` ports
  the static validation rules in `ALL_RULES` order (did-you-mean
  suggestions, literal coercion, the variable and fragment rules) and
  Canvas' analyzers: aliases 20, directives 5, depth 15, complexity
  375000. They run only on that miss path, only for signed-in requests,
  and only with default `graphql_tuning`. A document they pass still
  answers 500.
- GetRubric and the grades page's rubric assessments list an assessor's
  enrollments only where the viewer may read them, as `UserType#enrollments`
  does. Observers no longer see the teacher's enrollment.
- The shared-rubric query and GetRubric's submission id: a wrong-type relay id
  finds nothing instead of raising "Invalid input".
- Outcome group trees (Account/Course root) put `__typename` before
  `childGroups`, matching Rails' key order.
- SetOverrideScore writes its grade change into the monthly
  `auditor_grade_change_records_YYYY_MM` partition with a request id.
- Registered mutations place field errors at the request's own positions
  (PostAssignmentGrades' "not found" was on the wrong line).
- A student's submission comment streams to instructors with each one's own
  `read_state` (`unread` for a graded, posted submission), not `read`.
- GradebookSubmissionsQuery and GradebookStudentQuery page submissions in the
  order Rails' unordered SQL returns them, for every course (only moderated
  ones before).
- GetAssignments shows instructors `scoreStatistic` at any count
  (`can_view_score_statistics?`).
- GetUserCourseWork with `before` reports `hasNextPage: true` (a relation
  connection, not an array).

## What's left

- Bad cursors (`after: "!!"`): Rails answers "Invalid input" errors with a
  null connection. Rust's shared `paginate_connection` ignores the cursor.
  This affects 7 cases (6 gradebook, 1 rubrics). The fix belongs in the
  shared helper.
- UpdateSubmissionScore doesn't broadcast "Submission Graded". Rails
  creates the student's default notification policy row; Rust's
  `save_loaded_submission` has no broadcast policy. 3 cases.
- PostAssignmentGrades' job lists `submission_ids` in Postgres plan order:
  [2, 1] on Rails, [1, 2] on Rust. 3 cases; the effect is the same.
- Meta: 4 valid ad hoc documents Rails answers (complexity-big-first,
  page-size-over, page-size-negative, missing-arg) are outside the ported
  fields and still answer 500. An anonymous request with the persisted
  query flag on and an ad hoc query answers 500 (Rails runs it).
- `FieldsWillMerge` (conflicting field merges) isn't ported. A document
  that only it would reject still answers 500.
