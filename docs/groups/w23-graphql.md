# Wave 23 GraphQL (slot 5)

## Landed

- 073b043b6fa parses YAML flow collections in block mappings.
- 8ab457899a0 shares dashboard course menus and invitation queries.
- e7c20f1e283 shares visibility, grades, submission history, module,
  inbox, notification, HTML, stream clearing and Ruby error helpers.

The coordinator stopped the wave before the GraphQL handlers passed
all gates. No handler changes landed. Literal `Fallback(` occurrences
under `rust/crates/web/src/routes/graphql*` stayed **204 to 204**
(including one documentation example, 203 code occurrences). Calls to
`fb(` stayed 69 to 69. Both GraphQL routes were registered. The two
cp22 logs showed zero GraphQL proxies on recount, so the landed delta
is 0 to 0. The brief's three date hits were already covered for existing
graded topics by 614a72cfa2b. No full checkpoint was rerun.

## Left for the GraphQL worker

The tested work in progress is saved at
`/scratch/wave23/graphql/unfinished.patch` (58 files, apply on top
of the three shared commits). It reduces the literal count to 61 and
`fb(` to 20 locally. It includes topic creation, conversion, dates,
overrides and checkpoints, module visibility, grades and comments,
inbox pagination, rubrics, asset reports, dashboard and variable handling.
Keep assignment API changes with the resolvers. The remaining paths
include schema and node authorization, session and token handling,
assignment cascades, notifications, module and grading callbacks,
Kaltura, InstFS, accessibility and the outcomes service. Coordinate those
with the corresponding model, auth, jobs and integration owners.

- Final gate build passed. Web tests passed 35 with one ignored.
  YAML tests passed 3. Write safety flagged only three existing
  bookmarks sites.
- Earlier gate 1 ran 644 cases, 643 served by Rust, 544 identical.
  Differences included error report metadata, versions and stream rows.
  After fixes the interrupted final pass matched 28/28 date probes
  (baseline 8/28), 15/15 wave 22 cases and 42/48 edit probes.
- Gate 2 stopped after 109 Rails files and 23 Rust files out of 220.
  The course copy race passed 43/43 in both modes with
  `/scratch/wave23/graphql/waitspec.patch`. The commit script refuses
  spec paths outside rust/. The coordinator must land that fix separately.
- Gate 4 caught topic date, module and grade mutations. The inbox case
  did not expose the page truncation mutation. Rerun with a user page
  that has more than one result. Finish all gates before landing.
  Logs and briefs for resuming are under `/scratch/wave23/graphql`.
