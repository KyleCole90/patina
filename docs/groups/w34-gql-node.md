# GraphQL node and legacyNode, wave 34

## Result

| Gate | Before | After |
|---|---:|---:|
| cp33 reads rooted at node, identical status and payload | 2,058/2,670 | 2,670/2,670 |
| Rust 5xx where Rails answers | 612 | 0 |
| Populated UsageRights, teacher/student/outsider | 0/3 | 3/3 |
| w34/node including legacyNode, aliases and DB comparison | new | 21/21 |
| cp29 UI documents | 271/271 | 271/271 |
| w30–33 replay cases | 4,199/4,205 | 4,203/4,205 |
| Write-safety violations | 0 | 0 |

27b188cc963 added discussion permissions, participant and entry details,
versions, counts and Relay edges. It also projects grade statuses,
grading period groups, outcome descriptions, progress, comment bank
items and media track references. edb0c6e9609 added usage rights and
loader errors and removed the duplicate allocation rule path after
38b4a23ac01 landed. ModuleProgression and module statistics use
da000c16a98. The first 510 Rust-only failures cleared locally and the
remaining 102 cleared with the module resolver.

Slot 2 used the cp33 set C snapshot on an internal network. The filter
selected the 534 Type.field pairs whose generated query starts at node.
Rails creates a progression with database wall time on the first module
read. The paired rerun starts both servers with that Rails row and its
sequence restored. Each role matched 534/534, including anonymous.
Rails returned the requested key in 1,119 cases. The others include
null parents, empty lists and 614 matching HTTP 500 responses. The
coverage runner normalizes error report IDs.

The broad replay ran before integration. Gradebook was 81/82, then
82/82 on a fresh restore. Inbox was 269/270 and 268/270 on repeat due
to conversation participant ordering, above cp33's 266/270. All 4,205
were served by Rust. The final integrated run repeated node coverage,
w34/node, w34/peer_review (15/15), w33/content (25/25) and w33/people
(63/63). One earlier people run differed on notification policy order.
G4 shifted edge cursors by one. Two of three discussion cases failed
at the first cursor, with the outsider still denied. Restoring the
encoder cleared both differences.

## Remaining differences

Only error_reports differed in the aggregate public table comparison.
Both servers recorded 614 errors. Four Section.gradesPosted requests
omit assignmentId, optional in the schema and required by Ruby. Rust
reports the same error class and missing keyword but omits Rails'
process-specific object address and inspected section record.
AssignmentOverride, Checkpoint and RubricAssociation were reached
through other entry points in this corpus.
