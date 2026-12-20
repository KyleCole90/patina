# GraphQL peer review and allocation

38b4a23ac01 applies the course feature flag to peer review settings, reuses
assignment projections for PeerReviewSubAssignment and returns active rules
in ID order with search and pagination. A Relay rule requires course read
access. Its assessor and assessee require assignment grade permission.

| Gate | Before | After |
|---|---:|---:|
| PeerReviewSubAssignment identical | 172/580 | 580/580 |
| PeerReviewSubAssignment differing Rust 5xx | 408 | 0 |
| AllocationRule, connection, edge and wrapper identical | 8/95 | 95/95 |
| PeerReviews identical | 38/45 | 45/45 |
| Anonymous settings leaks | 2 | 0 |
| Scoped coverage including three Assignment selections | 233/735 | 735/735 |
| Scoped differing Rust 5xx | 500 | 0 |
| Populated and feature toggle cases | 0/15 | 15/15 |
| cp29 UI forms identical | 271/271 | 271/271 |
| w30–33 GraphQL replays identical | 4199/4205 | 4199/4205 |
| Fallback sites in changed files | 0 | 0 |

Slot 4 used an internal network. The coverage runner compared restored
set C snapshots for admin, teacher, student, observer and anonymous.
Each matched 147/147 with no public table differences. The cp29 run
matched 269 HTTP 200 and two 404 responses and all compared rows.
Write-safety found zero fallbacks after writes. G4 bypassed the course
flag only for anonymous readers and caught exactly acrossSections and
submissionRequired (733/735). Restored clean source and binary.

The generated root queries supply a regular assignment ID, so a null
parent accounts for most matches. Run w30/probe.py with w34/peer_review.py
on set C to exercise a published child, parent URL and IDs, points, both
flag states, filtered counts, nodes, edges and grader visibility. These
15 requests compare public tables per request. Arbitrary combinations of
inherited fields on populated children remain unmeasured.

The full replay had the cp33 discussion write and inbox differences
(155/156 and 266/270). Notifications matched 119/119. One avatar case
had reversed conversation_message_participants IDs with identical HTTP
responses. The repeat passed 4/4. Those writes are outside peer review.
After integrating assignment, submission, user and node changes through
ee200c77561, reran scoped coverage, populated probes, audit-b peer
(130/130) and w33 grading (86/86). No scoped differences remain.
Logs and the control patch are in /scratch/wave34/gql-peer-review.
