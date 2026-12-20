# Wave 33 GraphQL people and course fields

`34f6413428a` adds shared people resolvers for object roots, lists and
course connections. It covers profile and roster fields, groups, sections,
terms, enrollment roles, conversation participants and messages, activity
counts, signed-in dashboard cards and nested notification preferences.
Course settings continue to use the REST resolver for account inheritance
and locks. `b7cbf0bf690` reads the timestamps on course overrides needed
by the shared notification policy row.

## Rails comparison

Slot 12 used the wave 32 A–D snapshots. The w30 probe compared status
and ordered JSON, and restored the same seed and compared public tables
for writes. The generated run compared the final database dumps too.
The focused baseline used the cp32 fix build. The older suites use the
published cp32 reference.

| Gate | Before | After |
|---|---:|---:|
| Generated fields across five roles | 448/1540 | 1540/1540 |
| Anonymous subset | 268/308 | 308/308 |
| w33/people, set C | 17/63 | 63/63 |
| w33/inbox_nodes, set D | 0/10 | 10/10 |
| w30 six suites and teacher | 462/462 | 462/462 |
| w31 gradebook and dashboard | 154/154 | 154/154 |
| w31 audit B | 1240/1240 | 1240/1240 |
| w31 audit A reads, writes, modules and notifications | 918/918 | 918/918 |
| w31 audit A inbox | 266/270 | 266/270 |
| w32 sweep, public, anon, adhoc, adhoc2 and avatars | 904/904 | 904/904 |
| Total w30–w32 GraphQL | 3944/3948 | 3944/3948 |

The older replay total combines the initial build for sets A–C, the
rebuilt course override query for w30 notifications and set D, and
`4c17ec5a463` for w32 public. All 3948 requests were Rust-served.
The initial binary missed the override timestamps and matched 10/23
notification cases. After the fix it matched 23/23. An interrupted public
run was repeated in full. The final focused and generated runs include
the Account connection changes from `4c17ec5a463`, which closed the last
40 generated response differences.

The generator filter was
`^(User|Enrollment|Section|Group|GroupSet|Conversation|ConversationMessage|Course|Term|CommunicationChannel|NotificationPolicy|CourseDashboardCard|ActivityStream|CourseSettings)(Connection|Edge)?\.`.
Run coverage/run.py and coverage/report.py with that filter on set C.
694 responses reached the selected field. Other matches include nulls,
empty lists and errors. Populated cases in w33/people.py and
w33/inbox_nodes.py exercise these paths separately, including DB comparisons
for default policy creation. No external services are involved.

G4 added one to Group.membersCount. The five group probes went from 5/5
to 2/5. Teacher, student and admin saw 2 instead of 1. The mutation was
reverted and all five passed. Gate-profile check and server build passed.
Write safety reported zero fallbacks after writes.

## Remaining differences and limits

- The four inbox differences are participant order in createConversation
  for student, bulk, context recipient and observer. Both sides returned
  200. No sorting or comparison mask was added.
- On one restore Rails returned enrollment 4 before 1 in the unfiltered
  first page for three roles. Neither query specifies an order. The
  unchanged queries passed after a fresh restore. Twenty additional
  per-user probes cover teacher, student, TA and observer records without
  depending on the first page.
- Only error_reports differed in the generated DB comparison. Four
  Section.gradesPosted calls without assignmentId returned 500 on both
  sides. Rails records a Ruby argument diagnostic containing a live object
  address. Rust records an unsupported document. The 75 unsupported
  CommunicationChannel and NotificationPolicy node loads match Rails'
  errors. These objects resolve through user preferences.
- Generated identity and type selections do not establish support for
  arbitrary nested queries. Some user connections such as comment bank,
  discussion participants and submissions resolve only the type here.
  The enrollment invitation seed is empty. Standalone conversation
  messages are exercised through their parent conversation.
