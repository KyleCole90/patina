# Wave 26 LTI, slot 13

## Changes

- 787523f2738 makes the existing transitive encoding_rs dependency direct in the lockfile. ca6c4a50825 uses it to decode legacy POX, recovers malformed result XML, and handles Quizzes.Next attempt commit, revert and missing submissions.
- 00f86a21b9b shares the SQS sender with sessionless services. 56d8ed279c9 builds signed platform notices, including hello, submission and discussion contributions, and handles extended AGS score dates and database overflow.
- 623b96e8660 handles account and group tool selection and retrieval, LTI 2 registration, updates, basic launches and resource links. It expands requested tool capabilities, applies tool settings and signs the launch.
- d2a645b16e8 applies assignment callbacks when a retained line item still refers to a quiz, discussion, peer review or Mastery Paths page. It uses the assignments work in 4df21035d2b. The update keeps the requested line item response even when a linked quiz adjusts the persisted points.

- fd96cc5dc2d preserves login redirects and session IDs for anonymous browser GraphQL requests. The linked discussion tests cover ordinary and checkpoint replies. They use a0be0663802, 84c9edbd78d and the shared webhook serialization in 4f068b86ad0.
- 349bda80b66 supplies conditional release with unsaved quiz attributes and a course grading scheme. The editor uses the assignment worker's deployment and similarity checks from af6bd47a30a and 25c7a5f7175.

## Evidence

Slot 13 HTTP, headers, public database rows and served.py checks used both Rails and the gate-profile Rust server. The logs are in /scratch/wave26/lti.

- 23/23 grade passback cases, including malformed XML, Windows encodings, commit and reopen. YAML comparison preserves scalar tags and ignores mapping order and anchor names.
- 38/38 signed notice and extended AGS cases, including 23 SQS batches. The fake on slot 13 checked JWT signatures against the test key. The SQL source line and caret in timestamp overflow diagnostics differ between inline SQL and bound parameters. The comparison keeps the exception and value. Unsigned notification run 29/29.
- The six files exercising the first batch passed 680/680 in each mode. The final changes to the reopen and timestamp error paths were checked separately in the HTTP and row runs. The POX mutation failed six of eight cases as expected.
- Launch suite 150/150 in 16 files in each mode. The first Rust run preceded the HTML navigation, layout and invalid URL header fixes. Dedicated cases exercise those changes.
- Rails baselines passed 202/202 in 12 CreateDiscussionEntry files and 350/350 in 15 files reaching the new assignment page. No check-suite traffic reached the AGS line item update.

- Clean launch comparisons passed 30/30. The combined mutation broke both registration requests and all five selected quiz editor, discussion submission and linked assignment cases. The source was restored and checked against the saved clean tree.
- The AGS-only run passed 20/20. After merging the assignment editor and GraphQL changes, all 29 linked cases ran natively and matched, including 401 and login cases. A separate run of the 26 AGS and GraphQL cases passed too.
- Rust passed 552/552 twice. The last pre-split rerun passed 551/552. One browser assertion saw an extra character in a truncated discussion group name. The unchanged file passed 35/35 in each of stock Rails, external Rails and Rust on retry.

- After 8559a3a9dd0 the migration carried exactly the three quiz editor files with unchanged added and removed lines. The split build passed all 29 HTTP and database cases again. Of 350 assignment-page examples, 349 passed and one wiki editor focus assertion failed. The unchanged rce_next file then passed 38/38 on Rust. Its Rails baseline also passed 38/38.
- The write-safety check reported no new findings. After the split the default command scans the thin router. Passing the new crate source directories explicitly gave zero for LTI, assignments and GraphQL. The core scan still lists six findings in error_pages, feed_problem and page/mod outside this patch.

## Limits

POX recovery covers the exercised malformed inputs and does not implement all of libxml2 recovery. In particular, external entities are not expanded. The launch comparisons exercise representative capabilities and signatures. They do not exhaust vendor-specific variables or production Redis configuration. The assignment cases do not exhaust combinations of historical attempts, child overrides or grading policies.

## Remaining routes

The original routes/lti tree went from 14 literal Fallback sites at 4a8bbeffaa5 to zero. The final two grade passback passthroughs disappeared with e14940db34b (shared grading notification decisions) and 935ed25bb9a (service token verification). The asset processor and content item paths have none left. No new route registration was needed.

Across the wave, assignments/pages.rs went from 15 to zero. GraphQL's entry point went from 10 to 5 and ops_wave7 went from 3 to 1. These counts include other workers' changes. The remaining GraphQL sites belong to that area and do not guard LTI submissions.
