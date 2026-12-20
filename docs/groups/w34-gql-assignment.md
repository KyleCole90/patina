# Wave 34 GraphQL assignments

The five-role assignment replay matched Rails on 1,475 of 1,475 requests.
Each role matched 295 times. No covered request returned a Rust 5xx
where Rails answered successfully. The cp33 differences comprised 441
Rust-only errors and two anonymous peer-review booleans where Rails
returned null. Both servers returned 5xx on 67 requests.

| Same-snapshot replay | Before | After |
| --- | ---: | ---: |
| Assignment | 1,032/1,475 | 1,475/1,475 |
| Comment bank, discussion participants and two user submission lists | 30/70 | 70/70 |
| Assignment group, rubric and allCourses | 1,560/1,620 | 1,620/1,620 |
| New populated set C cases | New | 32/32 |
| UI forms | 271/271 | 271/271 |
| w30 through w33 | 4,199/4,205 | 4,198/4,205 first pass, 4,200/4,205 with repeats |

## Scope and verification

- `0c0949bb47f` resolves assignment children, viewer-specific dates and
  overrides, checkpoint data, grading identities, rubric associations,
  LTI processors and user lists. The integrated run included the peer
  worker's clean implementation of allocation rules and peer reviews.
  That code lands separately and is required for the assignment total.
- `074d841ef5d` adds assignment-group grade visibility, drop exceptions,
  rubric ratings and outcomes, homework tool settings and lazy file
  pagination for type-only selections.
- Run the coverage runner on set C with the filters saved in
  `/scratch/wave34/gql-assignment/{filter,tails/filter,people.sh}`.
  The masked public-table comparisons were clean. The set C probes in
  `scripts/graphql/w34/assignment.py` and `assignment_groups.py` include
  invited enrollments, two checkpoints, section overrides, moderated
  grading, scheduled posts, user rows, grade edges and tool placements.
  Tool URLs are local fixture values. These reads make no external calls.
- Inverting `RubricAssociation.useForGrading` reduced assignment matches
  to 1,470/1,475, one difference per role. Restoring it returned all
  five to parity. The write-safety scan found zero fallbacks after writes.

## Remaining limits

All 4,205 legacy requests ran in Rust. The designer roster and section
submission order differences matched on unchanged repeats from clean
snapshots. The final targeted replays matched 86/86 grading and
58/58 argument cases. Four inbox participant order differences and one notification
policy order difference remain, both known cp33 ordering issues. The UI
forms matched on 269 successes and two 404 responses.

The coverage totals include null parents and error responses. They prove
the selected queries and fixtures, including the populated probes, but
do not cover every selection or argument combination. In particular,
the new group grade projection supports pagination and score fields.
Enrollment-ID filters on that connection remain outside the tested scope.
