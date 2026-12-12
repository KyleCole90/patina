# Wave 23 accounts

The coordinator stopped the run before the Rust spec gate. No
implementation commit landed from this worker. The area had 287
`Fallback(` occurrences at d6b92e350f3 and 286 at 4a2d6fee888.
The one removal came from e7c20f1e283, which implemented the
monthly announcement cohort. The cp22 Rust and proxied logs
showed zero area proxies before and after this worker's changes
to the shared branch. There was no fresh checkpoint. The route
inventory had no unregistered area actions.

## Left

The unfinished work is saved outside the repo in
`/scratch/wave23/accounts/w23-accounts.patch` against a9aa8c831af.
It includes the gate scripts and seeds. The patch reduced the
area to 11 direct fallback sites locally. It still needs all gates
on the combined tree before any implementation should land.

- Account branding, settings, navigation, reports, admins,
  permissions, user removal, notifications, course lists, service
  integrations and update transactions remain unlanded.
- Registration, password resets, plugins, invitation transfer,
  public feeds, SIS uploads and grades, jobs, progress, feature
  flag callbacks and audit handling remain unlanded.
- Ten local sites still need Switchman and job shard pools. The
  shared database layer only connects the default shard. Coordinate
  with shell and the users, courses and jobs owners. One admin
  notice site still needs calendar-dash's notification planner to
  support all recipients and channels. The registration case with
  an observer also needs the users worker's merge changes.

## Evidence

The second build matched Rails for 837 of 950 cases including
HTTP, public database rows and Rust origin. A supplemental run
matched 26 of 27 audit cases. A simple merge differed in two
preference rows. Fixes after those runs, including shared-file
merges, still need verification. See the slot logs in
`/scratch/wave23/accounts/LOG.md`.

Rails completed 6,556 examples out of 10,579 planned, with three
module Selenium failures. No Rust spec comparison or gate 3
counts are available. The mutant compiled and its source was
reverted, but the rebuild and negative HTTP control did not
finish. Eleven earlier targeted Rust tests passed. The final
write-safety scan found only the three baseline bookmark findings.
