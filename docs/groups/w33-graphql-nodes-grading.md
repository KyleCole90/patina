# Wave 33 GraphQL grading nodes

## Result

The ten grading types and their connections matched every generated
response on slot 9. The populated cases exercise fields the generated
documents reach through null objects or empty lists.

| Gate | Before | After |
|---|---:|---:|
| Generated grading fields, connections and edges | 370/1745 | 1745/1745 |
| Differing HTTP 5xx responses | 1375 | 0 |
| Anonymous subset | 73/349 | 349/349 |
| Public tables differing after generated reads | error_reports | none |
| Populated grading cases | 5/86 | 86/86 |
| w30 six suites and teacher | 462/462 | 462/462 |
| w31 gradebook and dashboard | 154/154 | 154/154 |
| w31 audit B | 1240/1240 | 1240/1240 |
| w31a discussion reads, writes, modules and notifications | 918/918 | 918/918 |
| w31a inbox | 266/270 | 270/270 |
| w32 sweep, public, anon, adhoc, adhoc2 and avatars | 904/904 | 904/904 |
| w32 collation REST | 8/9 | 8/9 |
| Write safety | 0 | 0 |

The before column uses the wave 32 http-tail checkpoint binary for new
cases and cp32 for older suites. Set C is the w30 seed followed by
w31/seed_b.rb. Both servers used the same slot snapshots, frozen time
and w30 masks. The comparison covers status, body and public database
rows. No external calls were needed.

The generated gate selected 349 fields over five roles. Rails returned
the selected key 1181 times. Standard coverage passed on the first
commit. An earlier integrated run differed on two unordered submission
IDs. The final run also passed with the w30 CLUSTER setup for submissions
and enrollments after both restores. The generator and comparison were
unchanged. The 86 cases in `rust/scripts/graphql/w33/grading.py` include
two grading periods, a quiz, teacher and account rubrics, comments,
provisional graders, an anonymous assignment and partially posted grades.

The original historical pass matched 3945/3948. Full suite retries during
integration reached the table counts. Gradebook returned concluded
students in a different order, and discussion writes and inbox allocated
IDs in different orders. The differing cases changed on retry. No row
mask or application ordering was added. The REST difference remains
the cp32 quiz submission_users response key order. The final build ran
the focused and generated cases and repeated the 12 gradebook comment
cases. It passed 55 library tests with one ignored.

G4 forced grade access on the submission projection. The student and
observer cases failed on gradeHidden, giving 4/6. Restoring the normal
permission check gave 6/6. A separate populated case caught unposted
rubric points visible to these roles during development. The final
response keeps posted feedback with null scores and null rating points.

## Commits

- `f042998aea8` projects grading objects through direct roots and the
  shared connection renderer, including nodes and edges. Account and
  course rubrics use the same policy and criterion code.
- `5a4a747c367` handles populated quiz, submission comment and assessment
  fields and checks read_grade before returning unposted assessments.

## Remaining limits

- The generated set has no populated Quiz, GradingPeriod,
  ProvisionalGrade or RubricAssessment path. The focused suite covers
  those types, with limited combinations of nested fields and arguments.
  Some related connections accept only identity or type selections.
- Assignment and quiz dates with overrides still need per-viewer
  differentiation. Checkpoint child submissions, assignment visibility
  with overrides, active moderation roles and grader identity lists
  require their own filtered loaders. Anonymous comment display names
  need the ordered identity map.
- LTI launch and anonymous preview URLs need the corresponding launch
  and identity context. Grade-by-question user preferences, enabled
  Project Lhotse and populated VeriCite reports need feature-specific
  data. The resolver declines those unsupported branches.
- Registered UI documents keep their existing dispatch. New selections
  can fetch additional rows per node. No large-course throughput claim
  was measured.

Slot logs, the generated tables and the replay wrappers are under
`/scratch/wave33/graphql-nodes-grading/`.
