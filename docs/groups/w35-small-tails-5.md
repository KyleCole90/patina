# Wave 35 · small-tails-5

All three remaining real items in cp34 part 3 closed. Implementation
and regression gate in `31b77e22cdf`, based on `9c2577482db`.

## Results

| Rails vs Rust | Before | After |
| --- | ---: | ---: |
| Two-server content HTTP matches | 24/25 | 25/25 |
| Content tables with raw differences | 8 | 5 |
| Remote blueprint migration left queued | 1 | 0 |
| Teacher GraphQL | 120/127 | 127/127 |
| Grade mutations | 344/357 | 357/357 |
| Discussion writes | 150/156 | 156/156 |
| Checkpoint assignment YAML differences | 4/12 | 0/12 |
| jobs31 | 13/13 | 13/13 |
| jobs32 | 34/36 | 36/36 |

The jobs counts use cp34 as baseline. Its two unstable cases passed
this run. Archive sizes and submission insertion order can still vary.
The jobs gates ran two Rails drains and one Rust drain per case from
the same snapshots, comparing database, Redis, fake services and mail.
All harness containers ran on internal networks using slot 1.

## Remote jobs

Switchman loads the migration and its associations on the receiver
shard. The job creates the export and attempts the child import on the
invoking shard. Rust now preserves both scopes, translates IDs between
them, and records the exception and permanent-failure callback. In the
two-server fixture both workers hit the child subscription foreign key,
record one failed job and three remote error reports, and save
`exports_failed`. Removing just the migration tag restored `queued`,
one HTTP difference and eight differing tables. The other blueprint
instance job, `MasterTemplate#destroy_subscriptions`, also takes a
global receiver. Its separate remote drain matched both requests and
all tables.

The raw content harness still reports five tables. Attachments on both
servers differ in digests and generated JSON size. The blueprint JSON
matches after replacing temporary export directories. Error reports on
both servers differ in process identity and backtraces. The failed job
differs in worker name and backtrace. All other columns match, including
the handler, exception messages, export settings and migration results.

## Stored YAML

The cp34 seed submitted after noon UTC, with a stored 0.00 deduction.
Rails orders an already loaded non-null deduction before the trailing
grade even if the value stays zero or is cleared. A control starting
with nil kept column order even when the new value was zero. Replaying
the original binary reproduced all 26 differences. A separate raw
comparison of version and stream YAML passed 7/7, 13/13 and 6/6 without
normalization on those cases.

Checkpoint imports preserve the parent aggregate fields, date fields
and assignment settings in access order. The jobs32 checkpoint case
now compares assignment versions independently of submission ordering,
normalizing only generated LTI context UUIDs. The original binary
failed on assignment 5 v2/v3 and 6 and 7 v2. All 12 now match. The three
submission versions that differ by insertion order also vary across
Rails runs.

Gate logs and controls are in `/scratch/wave35/small-tails-5/`.
The gate builds and write-safety check passed with zero fallbacks
after writes. No spec patches were needed.
