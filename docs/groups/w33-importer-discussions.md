# Discussion imports and blueprint checkpoints

Implementation `c610ec9b9e1`. Slot 4. The baseline is cp32 after
`fd4d994fdea`. The final build used `98c98778883` plus this change.
It includes the default post policy timestamp fix in `62ca8860eb6`.

## Results

| Rails vs Rust | Before | After |
| --- | ---: | ---: |
| Course copy, differing discussion side tables | 4 | 0 |
| Rails cartridge import, differing discussion side tables | 4 | 0 |
| Rust cartridge import, differing discussion side tables | 4 (w32) | 0 |
| Course copy, all differing DB tables | 23 | 16 |
| Rails cartridge import, all differing DB tables | 24 | 16 |
| Rust cartridge import, all differing DB tables | 24 (w32) | 16 |
| Blueprint checkpoint, differing assignment fields excluding random IDs | 6 | 0 |
| Blueprint checkpoint, differing submission fields excluding generated values | 8 | 0 |
| Blueprint checkpoint, missing submission versions | 3 | 0 |
| Blueprint checkpoint, missing post policies | 3 | 0 |
| Blueprint checkpoint, missing scores and score metadata | 2 each | 0 |
| Blueprint checkpoint, missing scheduled alerts | 2 | 0 |
| Blueprint checkpoint, missing views, streams and instances | 1, 1, 2 | 0, 0, 0 |
| Fallback sites in changed files | 0 | 0 |

The CC harness restored the same login and remote databases for each
mode. The four tables are discussion_topic_materialized_views,
discussion_topic_participants, stream_items and stream_item_instances.
Post policies also matched in all three scenarios. The topic GETs
returned 200 in both modes. Their remaining differences are random
assignment LTI UUIDs and the signed parameters containing those UUIDs.

The job harness restored one enqueued checkpoint sync for two Rails
runs and one Rust drain. It compared 68 tables, Redis, mail and local
fakes. The harness excludes columns that vary between Rails runs,
including version YAML. Version counts and submission version links
match. No fake, mail or Redis differences appeared.

G4 changed the generated empty view to `[123]` in a rebuilt jobs
binary. Copy reported all four changed JSON structures. The clean
builds before and after the mutation had zero view differences.

## Remaining differences

The full CC scenarios still fail with 21, 22 and 22 total differences
respectively. Files, tools, module tags, migration state and their
dependent records are outside this change. The graded topic has five
assignment versions on both sides, but Rails serializes fields in
attribute access order during its multiple saves. The Rust version
writer still orders some fields differently. The checkpoint gate is
0/1 overall due to package size, export and migration settings,
folders, blueprint tags, migration results and progress.

Logs and adapted harnesses are under
`/scratch/wave33/importer-discussions/`. See `final-*.log`,
`jobs/final.log` and `g4.log`. The cp32 baseline logs are under
`/scratch/wave32-leftovers/cp32/{cc,jobs32}/`.

## Selenium

All 82 example IDs had equal statuses across Rails, normal Rust and
jobs-only Rust after retrying one Rails timeout. Each mode had 74
passes, 7 pending and 1 failure across blueprint_discussions_spec,
conditional_release_spec and the five content_migrations files.
Rails initially had 73 passes and 2 failures. The checkpoint example
hit a 10-second AJAX timeout and passed unchanged on retry. All three
modes failed to find the Create course button in
`new_course_copy_spec.rb[1:6]`. No spec or wait changes.
