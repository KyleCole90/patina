# Wave 33 GraphQL field coverage

The [field table](../graphql-coverage.md) measures a public course on the
w30 + w31 seed B extension (set C), on slot 7. See the
[runner instructions](../../scripts/graphql/coverage/README.md).
The baseline used the saved w32 http-tail server, before the final w32
Course changes. The last replay used 4c17ec5a463 plus the change in
685c3933a49. That includes the content and people ports. The improvement
across the schema is shared work.

| Gate | Before | After |
|---|---:|---:|
| All field and shape requests | 3333/11090 | 6938/11090 |
| Anonymous, including shapes | 902/2218 | 1805/2218 |
| Account | 42/90 | 90/90 |
| AccountConnection | 3/15 | 15/15 |
| Query | 102/140 | 140/140 |
| Account, AccountConnection, Query, Mutation and payloads | 652/750 | 750/750 |
| Public tables differing in that subset | 1 | 0 |
| Write safety findings | 0 | 0 |

- 82c6d132442 adds the introspection generator and runner. 069f634ce81
  records the baseline. The runner restores the same DB and Redis state
  before each server, checks Rust attribution, compares ordered JSON and
  HTTP status, then compares the aggregate public tables with the w30 masks.
  The two servers ran on a private internal network. No external services
  were exercised.
- 4c17ec5a463 adds Account permissions and connections, collection roots,
  instructor and notification fields, and anonymous viewer handling.
  685c3933a49 extends anonymous proficiency reads and defers tag connection
  resolution until the parent passes visibility. The last change removed
  13 differing 500s. Four submission order differences also disappeared
  on that run.
- G4 changed the account course-list permission to manage_site_settings.
  The admin lost the connection. The focused gate went from 750 to 749
  matches, then back to 750 after restoring the source. The integrated
  build repeated 750/750 with no DB differences.
- Earlier resolver build, before merging the people and content changes,
  matched 3942/3948 in the w30–32 replays. Rust served all 3948. Four
  createConversation participant orders and two notification_policies
  ID allocations differed. Dashboard rechecked at 72/72 after extracting
  the shared instructor and notification renderers. GraphQL library tests
  passed 54 with one ignored before integration. The full generated sweep
  and focused gate were rerun after integration.

## Remaining work

The generator runs 2114 individual read selections and 104 type-shape
requests per role. Mutation and unreachable types use introspection only.
The gate does not execute arbitrary mutations or prove a payload returned
after a write. The seed, viewer permissions and one chosen path per type
limit which fields run. Rails returned the requested key in 4437 reads,
377 anonymous. Of those anonymous reads 157 matched. Matching null
parents, empty lists, missing fragment types or shared errors are not
evidence that the nested resolver ran.

The last sweep had 4142 differing Rust 5xx responses. The full DB diff
was limited to error_reports. The other ten mismatches are module item
content selecting _id on ExternalUrl or ModuleExternalTool when the
seeded content is an assignment. Rails returns an empty object and Rust
returns the assignment ID. These are content fragment conditions.

Remaining differences grouped by entry point, including descendant fields,
were submission 1235, assignment 1113, node 763, peerReviewSubAssignment
408, user 276, moduleItem 225, rubric 53, assignmentGroup 43 and allCourses
36. These run through grading, content and people node selections outside
the focused subset. The table predates later worker integrations. Account
connection identity checks do not cover arbitrary nested filters or
nonempty institutional tags. Replays and per-case differences are retained
under /scratch/wave33/graphql-coverage/out.
