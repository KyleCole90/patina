# Wave 33 importer outcomes (slot 3)

## Results

The two-server CC gate used the wave 32 full-course seed and compared
Rails and Rust from identical database snapshots. The baseline is the
cp32 fix run (gfix_copy and gfix_import_rails). The final job binary
included the new-tool unified ID job also implemented by importer-lti.
It predates integration of the separate files, LTI, discussion and
override changes. It ran on an internal network with no external endpoint.

| Gate | Before | After |
| --- | ---: | ---: |
| Full copy, tables with differences | 23 | 20 |
| Full CC import of Rails package, tables with differences | 24 | 21 |
| Outcome group and outcome tables, each scenario | 2 | 0 |
| Rubric and assignment outcome alignment tags, each scenario | 2 wrong or missing | 0 |
| Rubric creation version, each scenario | missing | exact |
| Full copy participation refresh | absent | exact |
| CC import migration progress | running 95 | completed 100 |
| Cross-shard outcomes/rubrics REST | 14/14 | 14/14 |
| Cross-shard GraphQL | 6/6 | 6/6 |

The focused copy includes a nested outcome group, a two-criterion
rubric and assignment, and conditional release enabled on the source.
Both GraphQL reads (alignment stats and root group), the REST outcome
and rubric reads, and denied and anonymous requests matched. The course
settings and all five version rows matched. The assignment GET differed
only in the random LTI context UUID and its signed parameter. The two
different tables were assignments (UUID) and generated attachments
(archive sizes and checksums). G4 removed the assignment alignment on
the Rust side after drain. The gate caught both the tag row and the
GraphQL alignment counts, taking failures from 3 to 5.

## Changes

- 62ca8860eb6 records symbol-keyed criteria in Rails order, preserves the
  source outcome ID for copies, leaves local group root IDs null and uses
  the shared alignment writer. It records rubric and assignment versions,
  applies conditional release before content at progress 30, retains
  imported group and unsaved tag keys, and runs the participation,
  progress, audit and source folder callbacks.
- 4b27fa1abc6 orders imported module items after manual ones without
  reserving positions for missing resources, uses the Rails tag defaults,
  and records rubric-linked assignment attributes in save order.

## Remaining differences

- The full gate still needs a combined run. Only two external tool tags
  and one attachment reference differed in content_tags. Tool warnings,
  placements and settings belong to importer-lti. Imported attachment and
  folder order, media, source course detection and resource maps belong
  to importer-files. Audit rows require that source detection. In the
  first run with source detection enabled the audit rows matched.
- On CC import the refresh job ID is 21 vs Rails 23. The Rails SQL trace
  shows two earlier Attachment#infer_encoding jobs. The files worker adds
  those callbacks. Both modes enqueue the two unified tool ID jobs in
  the final gate. The LTI worker owns that enqueue in the moved module.
- The full run had 27 vs 34 versions and 15 vs 16 post policies. The
  missing topic assignment saves and policy, stream and participant
  rows are in the discussion worker's scope. The syllabus save and
  linked HTML versions also depend on other importer changes. Exact
  full-course version YAML after integration is unverified.
- The seed produces Kaltura error reports and failed jobs with
  runtime-specific backtraces. Assignment UUIDs are generated separately.

Logs and scripts are in /scratch/wave33/importer-outcomes. Use final.log,
finalfocused.log, finalg4.log, trace2.log, trace3.log and r29_*.log.
The second.log run used a stale worker binary and is excluded.
