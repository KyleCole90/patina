# Wave 33 blueprint sync and importer infrastructure

`9a2a21ec361` packages QTI resources using the converter's package-root
helper, including unlisted files and preferring web_resources when present.
`aa0b5f3f250` keeps the plugin's immediate-import default out of saved
blueprint settings. The import now starts and completes its progress
(queued at 95 → completed at 100). Exports use global identifiers.
Unspecified tag restrictions, downstream changes and migration results
stay SQL NULL. Empty child wikis get a tag. One jobs helper resolves the
login default account relative to the job shard. Local-ID writes on an
explicit job pool now stay on that pool during HTTP job drains.

Copy workers and API saves share conflict checks for shifting dates,
removing dates and sending notifications. Validate API settings before
inserting so a rejected copy does not consume an ID or leave a created
row. Preserve the distinction between regular saves and template save!.

## Gates

Used slot 6. The two-server fixtures restore the same login and remote
Postgres snapshots, use a fixed clock and drain jobs on each side. The
blueprint fixture exercises 401, 403, enablement, association, sync and
four GETs. All nine responses matched in each assignment-group case.
Raw counts below count HTTP responses and changed tables, once each.

| Case | Before | After | After verification |
| --- | ---: | ---: | ---: |
| Assignment group on login shard | 9 | 1 | 0 |
| Assignment group on remote home shard | 19 | 1 | 0 |
| Three invalid copies and one valid copy via API | 5 | 0 | 0 |
| G4, persist import_immediately again on login | 1 | 3 | 2 |

The clean Rust baseline was `6a90405dc60` for sync. The API baseline
was the intermediate build before pre-insert validation. It returned
different 400 bodies and persisted three invalid rows. Now responses
are 400, 400, 400 and 200, with only the valid migration in the DB.
G4 restored queued/95 and changed content_migrations.migration_settings.
For each raw attachment difference, verify.py checks recorded size and
MD5 against each saved export, then requires identical bytes after
substituting the temporary export directory and identical remaining
columns. The gate rejects any other change.

For the home-shard cases the harness sets the perform_exports job to
shard 2 with its local migration ID on both sides before drain. The
login-shard case needs no change. The untouched remote test-mode queue
uses shard 1 and a global migration ID. Rails hits a foreign-key error
and records exports_failed while Rust leaves the migration queued.
That separate failure-path replay remains at 10 differences (1 HTTP,
9 tables). It cannot serve as the reference for a successful sync.

## Other checks and limits

- All 16 blueprint spec files passed in stock, external and Rust-only
  jobs modes, 98 examples each. The final Rust rerun also passed 98/98
  with an empty delayed and failed jobs audit. The replay binary was
  built before rebasing over the equivalent empty comment default
  from `4b27fa1abc6`. The merged code passed the commit guard.
- Cartridge library tests went from 15 passing and 2 failing to 17
  passing, with 6 ignored throughout. A Rails runner confirmed the two
  package layouts and four date-option combinations. Native QTI 1.2
  bypasses the Python converter, so Python-generated intermediate
  files were outside the packaging test.
- Additional mixed-content runs included an assignment, page, module
  and discussion. Login went from 13 to 4 raw differences and remote
  home from 30 to 5. The assignment UUID and its signed parameter
  vary per import. Export JSON agrees after key ordering and temporary
  paths. The tested build predates the discussion materialized-view
  callback in `c610ec9b9e1`. The remote assignment and page GETs
  also include child and restriction flags omitted by Rails despite
  matching tag rows. Those serializer differences remain open.
- Replays, snapshots, verifier, mutation and logs are under
  `/scratch/wave33/importer-blueprint/`. No spec patches.
