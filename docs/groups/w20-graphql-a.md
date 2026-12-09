# w20 graphql-a: GraphQL A-M files (slot 4)

Worktree base b6cc6d6f42a. `Fallback(` in my area (graphql.rs, doc,
exec, helpers, introspection, ops_batch2/3, ops_dashboard,
ops_discussions, ops_extra, ops_grading, ops_inbox_outcomes,
ops_modules, plus read state in ops_wave7): 350 -> 323; all
rust/crates: 6888 -> 6861. Proxied reasons hit by cp19 spec traffic in
the area: 1 ("entries read state no active entry") -> 0. No unregistered
GraphQL routes.

## What changed
Six commit-paths requests, queued 20:19-20:36 (SHAs in
/scratch/wave20/graphql-a/LOG.md once they land):
- "graphql: shared section and user visibility helpers": helpers.rs
  EnrollmentVisibility (enrollment_visibility_level_for,
  apply_enrollment_visibility, users_visible_to), user_node_visible
  (GraphQLNodeLoader User), in_request_zone; db graphql_rows queries.
- "graphql: entrypoint answers odd query and variables": String
  variables, non-String/missing/blank queries, non-hash variables for
  CreateSubmission/CreateDiscussionEntry, as graphql-ruby 2.5.23 and
  get_context answer them (500s with ErrorReports, or errors).
- "graphql: lock dates in the request zone, read state": lock
  explanations print in Time.zone, so 9 UTC-only guards went; read
  state with no active entry answers an empty list.
- "graphql: section, override and other-user visibility": quizzes,
  pages, discussions, gradebook assignments and asset reports use
  DifferentiableAssignment (module overrides on quiz and topic items,
  observers); course users, gradebook enrollments/submissions and
  assigned students use enrollment visibility (limited/section TAs);
  dashboard and inbox reads of another user answer Rails' nulls.
- "graphql: w20 gate scripts for zones and viewers".
- "graphql: ErrorReports match Rails' request meta": on=<operationName>
  in meta_headers and X-Canvas-Meta; no format param on /api/graphql.

## Gates
- Gate 1, slot 4: exec harness (4 users, every known variant) 1648/1648
  with users in America/Denver and in UTC under a Pacific/Honolulu root
  account (tz_seed.rb puts the course in Tokyo, locks a topic, adds
  differentiated quizzes/pages/topics, a module override for another
  section); raw cases 32/32 (odd queries/variables, read state);
  rows.py public-schema row diff 32/32 (ErrorReport backtrace masked);
  extra viewers (limited TA, observer, lone observer) 628/636: the 8
  are SpeedGrader_LtiAssetReportsQuery as an observer, identical on the
  cp19 binary (pre-existing).
- Gate 2: 116 check-suite files that send the touched ops (2192
  examples), rust mode: all pass except files that fail the same in
  Rails alone (selective_release_item_assign_to 3/3) and a
  gradebook_grade_detail flake (REST-only examples, pass alone; Rails
  alone 0). 10 files rerun in both modes after the 18:55 slot-DB wipe.
- Gate 4: graded topics always visible -> 4 GetDiscussionsQuery student
  diffs per zone run; reverted -> 0.
- table_tests pass; write-safety check.py 0.

## Left, and why
- SpeedGrader_LtiAssetReportsQuery as an observer: Rust answers
  submission null, Rails a submission with null reports (pre-existing).
- X-Canvas-Meta `ge=t/f` (GraphQL errors present) isn't added by Rust.
- 'entry participant deleted topic' guards in ops_wave7: Rails serves
  deleted topics for the participant mutations (graphql-b probed);
  needs a deleted-topic fixture and gates. Not started (deadline).
- Mentions (5 sites): need libxml2 HTML4 parse semantics.
- Access-token scope check, anonymous persisted queries.
- GetModuleItemsStudent override-only and item-type families.
- ops_grading section-limited sites: asset reports, gradebook student,
  peer review, grade summary.
- GetUserCourses/Statistics for a visible other user.
- helpers.rs position/id guards: unreachable or real id ambiguities.
