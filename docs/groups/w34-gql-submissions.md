# Wave 34 GraphQL submission reads

Implementation `707f6efff90` resolves history by version, shares grade
visibility and checkpoint projection with the grading documents, and
adds quiz attempts, audit actors, asset reports, AI results, anonymous
comment names, preview URLs and VeriCite data. Quiz dates use the
existing per-viewer quiz resolver. Assignment overrides and grader
identity lists are shared with the assignment worker's `0c0949bb47f`.

| Slot 1 gate | Before | After |
|---|---:|---:|
| Submission entry point, five roles | 741/1565 at cp33 | 1565/1565 |
| Rust 5xx where Rails answered normally | 824 | 0 |
| Populated reads | 18/21 on first build | 29/29 |
| Public tables differing on generated reads | error_reports on first build | none |
| UI replay | 271/271 | 271/271 |
| Historical GraphQL cases | 4199/4205 at cp33 | 4198/4205 on first pass, 4203/4205 with retries |
| G4 history filter, mutant then clean | 0/2 | 2/2 |
| Write safety | 0 | 0 |

All 313 fields per role matched. Rails returned the requested key 681
times. Both servers raised the same five errors, including the non-local
return in the history provisional-grade resolver. The coverage runner
compared status, body and public tables from the same set C snapshot.
The isolated network had no external egress. LTI and VeriCite fixtures
use loopback URLs and stored rows. Reads made no outbound requests.

The new cases in `rust/scripts/graphql/w34/submissions.py` compare all
public tables per request. These include prior-attempt and alias filters,
draft ownership, checkpoint grades, quiz regrades and section overrides,
anonymous and moderated names, feedback, audit events, AI ratings, LTI
launch and asset data, and VeriCite scores. G4 inverted the history
include-current check. Both teacher and student saw an extra attempt.
The restored binary matched both. The integrated build on `0c0949bb47f`
repeated all 1565 generated and 29 populated checks. The queue merged
the later assignment changes in `074d841ef5d` without conflict.

All 4205 historical cases were served by Rust. Full retries of gradebook
and arguments passed 82/82 and 58/58. Both public submission-order
differences passed unchanged on focused retry, as did cc-group.
The remaining inbox cases cc-student and cc-context-recip differed in
conversation participant order, a known cp33 issue. Inbox matched
267/270 on the first pass against 266/270 at cp33. No masks changed.

## Limits

The local Lhotse visibility hook always returns false in both languages.
Stored grade results and the disabled feature response were exercised.
The enabled eligibility path reuses the existing submission validator
but could not be exercised by setting the account or course flag.
No external provider was contacted. Generated reads do not establish
parity for every nested selection, group or module override combination.
Logs and replay wrappers are in `/scratch/wave34/gql-submissions/`.
