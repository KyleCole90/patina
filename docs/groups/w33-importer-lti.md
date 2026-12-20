# Wave 33 course copy and LTI import

Implementation ae2cf6f6ecc. The comparison used 4c17ec5a463 plus the
implementation, including the outcome, discussion and module-ordering
work in 62ca8860eb6, c610ec9b9e1 and 4b27fa1abc6. The commit also
includes a clean merge with the subsequent blueprint changes. Those
changes were outside the last replay.

## Results

| Gate | Before | After |
|---|---:|---:|
| Course copy, DB tables with differences | 25 | 13 |
| CC import of Rails package, DB tables with differences | 24 | 13 |
| CC import of Rust package, DB tables with differences | 24 | 13 |
| Tool rows with different settings and identity hashes per CC scenario | 2 | 0 |
| Missing placement rows per CC scenario | 1 | 0 |
| Assignment tool tags with different attributes per CC scenario | 2 | 0 |
| Missing security warnings per CC import | 2 | 0 |
| copy_w29, passing cases | 0/1 | 1/1 |
| copy_w29, incorrect LTI 1.3 deployments | 4 | 0 |
| copy_w29, missing controls and history entries | 4 + 4 | 0 + 0 |
| Two-server devkeys, lti13, lti11, content failures | 0 / 1 / 0 / 10 | 0 / 1 / 0 / 10 |
| Fallback sites in the changed files | 0 | 0 |

The CC baseline is the wave 32 exporter replay and the wave 33 files
worker's initial replay. The checkpoint summary used 23 for copy. The
table uses the 25 differences in the raw replay. The full-table changes
include other workers' commits.

The CC gate restored matching databases for Rails and Rust, drained
jobs, compared responses and rows, and checked every external-tool tag
including IDs, comments and positions. All six tags matched in all three
scenarios. The remaining content tag difference points to an attachment.
The seven migrations in copy_w29 passed across 72 tables, Redis, mail
and local fake state. Two Rails runs identified unstable columns. Rust
ran 12 jobs. G4 replaced the imported identity hash with the duplicate
marker and the gate caught four incorrect hashes. Both subsequent clean
runs passed. Write safety found zero fallbacks after writes.

## Changes

The converter retains an empty vendor list for Canvas-only extensions.
The importer merges custom fields, normalizes sizes and placement
settings, saves indifferent hashes, resolves the local developer key
while retaining the global client ID, and persists tool identity,
placements, controls and registration history. It queues the unified ID
lookup and warns about placeholder credentials on legacy tools.
Assignment tags use the imported deployment and Rails defaults.

The widened jobs comparison also needed insertion-ordered attachment
paths, lazy assignment groups, syllabus versioning on the course account,
and explicit course date defaults in the migration zone. A Rails trace
showed that adjusting dates saves even undated text attachments, which
queues encoding inference on the copy.

## Remaining differences

No tool-row differences remain in these cases. The raw CC gate still
reports 13 tables and five response differences per scenario, including
file ordering and links, media, generated IDs, version YAML, and different
Rails and Rust backtraces for the same missing Kaltura configuration.
These figures precede the files worker's integration. The unchanged
shard failures cover the tool launch access name and cross-shard content
including the Rails test-mode blueprint failure. The gates exercise local
registrations and exported deployments. They do not establish parity for
every invalid developer key, cross-institution translation or vendor
extension.

Logs and comparison scripts are in /scratch/wave33/importer-lti, including
fourth-cc.log, fourth-job.log, fourth-shard.log, tool-rows.py and g4.log.
