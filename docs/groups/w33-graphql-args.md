# Wave 33 GraphQL course arguments

| Change | Commit |
|---|---|
| Course argument probes and schema generator mode | `98c98778883` |
| Course queries, filters and statistics | `7178df4db5e` |

Course users and their count now share the same visibility, enrollment
state, enrollment type or role, ID, test-student and search filters.
Sorting precedes pagination. The direct and nested ID forms accept legacy
and Relay IDs. Nested input variables are resolved in the root executor.
Group and group-set lists include differentiation tags only when requested
and permitted. Files use the scoped viewer and search term. Rails raises a
missing-column error for non-admin attachment scopes on this schema. The
replay compares the error report as well as the response.

Course submissions apply the timestamp and due range criteria, ordered
fields and peer-review feature gate. Rails accepts sectionIds here but
does not apply a section predicate in CourseType. The Rails schema has no
allSubmissions field. The probe checks the actual unknown-field error.
All eight submission statistics use the selected observed student or
viewer, including grading-period and date-range arguments. Pending review
counts as submitted but ungraded in submittedNotGradedCount while remaining
eligible for due counts.

## Results

Slot 13, set C from w30 followed by w31/seed_b.rb, with the cp32-fix-rust
binary for the new-case baseline. The probes compare status, response and
public rows from restored snapshots. The generator compares aggregate DB
effects after each side. These reads require no external services.

| Gate | Before | After |
|---|---:|---:|
| w33/args | 1/58 | 58/58 |
| w33/conditions | 1/15 | 15/15 |
| coverage/run.py and report.py with --arguments | 10/70 | 70/70 |
| w30 six suites and teacher | 462/462 | 462/462 |
| w31 gradebook and dashboard | 154/154 | 154/154 |
| w31 audit B including meta and grading | 1240/1240 | 1240/1240 |
| w31a discussion reads, writes and modules | 799/799 | 799/799 |
| w31a notifications | 119/119 | 118/119 then 119/119 |
| w31a inbox | 266/270 | 268/270 |
| w32 sweep, anon, avatars B and D | 146/146 | 146/146 |
| w32 adhoc and adhoc2 | 64/64 | 64/64 |
| w32 public | 694/694 | 693/694 then the differing case matched |
| GraphQL Fallback( sites | 0 | 0 |

The existing-suite baseline is cp32. The first full pass matched
3944/3948. All 3948 responses were served by Rust. The four named paging
cases and complexity-big-first already matched in a local cp32 rerun.
They matched again on the combined build. The library tests passed 54
with one ignored. The write-safety check found zero fallbacks after a write.
Disabling descending roster order produced 0/7 against 7/7 clean.

After merging the content, people and account root changes through
`4c17ec5a463`, I rebuilt and reran both focused suites, all 70 generated
arguments, adhoc, adhoc2 and b_meta. All matched. The public subsets
for filters (33), files (9), roster (18) and statistics (9) also matched.
The commit guard merged the unrelated proficiency and tag root checks
from `685c3933a49`. They leave the course paths above unchanged.

## Remaining differences

- Inbox cc-student and cc-observer returned participants in different
  orders. This was also present on the reference binary.
- The first dash-invite setup picked different built-in StudentEnrollment
  role IDs using LIMIT 1 without an order. The full notification rerun
  passed unchanged.
- Public filter-teacher-sub-students-empty returned the same five
  submissions in a different order. A subset rerun moved that difference
  to filter-teacher-sub-students. The final query uses the original
  assignment type predicate when peer reviews are off. All 33 public
  filter probes passed together on that build. An unrequested order
  remains dependent on the PostgreSQL plan.

No assigned argument case remains divergent. No spec changes or new crates.
