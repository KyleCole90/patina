# w31 graphql-gradebook

Goal: answer the gradebook and dashboard UI GraphQL documents left at
w30 (`w30-graphql-coverage.md`, "What's left") with the same status,
payload and DB writes as Rails.

## Result

| Gate | Before | After |
|---|---|---|
| The 12 document forms below, Rust 500 / Rails 200 | 12 | 0 |
| w31 replay gate, gradebook.py (slot 12, fresh seed, 2 passes) | n/a | 82/82 identical, all Rust |
| w31 replay gate, dashboard.py (slot 12) | n/a | 72/72 identical, all Rust |
| w30 replay gate (6 files, slot 12) | 335/335 | 335/335 |
| G2 both-modes, 4 spec files (slot 12) | | 0 Rust-only failures |
| G4 mutant (people.rs grades read check made `true`) | | caught: en-student DIFF |
| write-safety check.py flags | 654 | 654 |

Documents: GradebookQuery (plain, apollo), Gradebook__GetAssignmentGroups,
Gradebook__GetAssignments, Gradebook__GetEnrollments, Gradebook__GetUsers,
GetDashboardCards and GetDashboardActivityStreamSummary (both
`dashcard_query_enabled` variants), GetUserCoursesWithGradesConnection
(plain, apollo).

Commits:

- 5dc58e6f615 Answer the gradebook and dashboard GraphQL docs
- d2e1fbaaa98 Add the w31 gradebook GraphQL replay gate
- 74f79c9d895 Read gradebook rows in Rails' unordered order

Replay gate: `W30_DIR=<out> SLOT=<n> W=1500 python3
rust/scripts/graphql/w30/probe.py rust/scripts/graphql/w31/<file>.py`.
The seed is `rust/scripts/graphql/w31/seed.rb`, which runs the w30 seed
and adds the rest. Cases send real populated variables for each viewer
(teacher, student, second student, observer, invitee, admin, outsider,
anonymous) and empty variables for every document. Write cases cover
grading periods (current, not current, by id, null), deleted and
concluded rows, overrides, inactive and section-limited enrollments,
avatars and non-collaborative groups.

G4 ran on the code before 74f79c9d895. en-inactive and en-limited also
differed in that run; that was the heap-layout effect 74f79c9d895 fixes.

G2 specs (external and rust):
- enhanced_srgb/srgb_spec: 21/21 in both modes, and 21/21 in rust
  mode again after the order fix.
- dashboard/dashcards_spec: 22/23 in both modes. "loads prefetched
  dashcards" counts in-process requests, so it fails against any
  external server.
- widget_dashboard/student_experience/dashboard_course_grade_spec: 9/9
  in both modes.
- gradebook/gradebook_student_column_spec: 12/12 in both modes.

## Notes

- Code layout: `ops_w31_gradebook` (mod, gradebook, people, dashboard,
  scheme) and `canvas_db::graphql_w31_gradebook`. GradebookQuery reuses
  the single-connection gradebook resolvers. It cuts each connection to
  `default_page_size` and builds each group's `assignmentsConnection`
  with the same builder as Gradebook__GetAssignments.
- GradebookQuery:apollo is no longer registered on its own. The
  projection answers it from the plain document and fills in each
  `__typename` from the schema.
- Dashboard card mapping (`map_courses_for_menu_parts` and its helpers)
  moved from web-users to web-core so web-graphql can reuse it.
  `frontPageTitle` creates the course wiki the way Rails does:
  `Course#wiki` calls `wiki_for_context`.
- Order: Rails reads `course.all_enrollments`, the visible-student pluck
  and `submissions_connection` with no ORDER BY, so the planner and the
  heap layout decide the order. After a fresh seed, Rails' planner
  chose an index scan. Rust now reads each page's order with Rails' own
  SQL text, the same way `rails_order_submission_ids` already did:
  inlined ids, the plucked user ids with duplicates kept, and the same
  LIMIT. The shared `gradebook_enrollments` (GradebookEnrollmentsQuery)
  reads in `ctid` order.
- The replay gate's restore is DELETE plus COPY, so each server's write
  run gets its own heap layout. `probe.py` now runs CLUSTER on a case
  file's `CLUSTER` tables after each restore, so both servers start
  from one layout. gradebook.py lists `enrollments` and `submissions`.
- `EnrollmentType#sis_section_id` is always nil in Rails: the value
  inside its `if` is discarded. Rust matches that.

## What's left

- `favoriteCoursesConnection` does not write Rails' cache counts. That
  is a Rails.cache write, not a DB write, so the gate cannot see it.
- Avatar URLs with the `avatars` service on take the shared
  `resolve_avatar_url` path. The gate covers only the service-off case.
