# Course import versions

Implementation 6f32f11b657, tested from 70d82ce3869 on slot 7.

| Gate | Before | After |
| --- | ---: | ---: |
| Course copy, differing version YAML | 8/34 | 0/34 |
| CC import of Rails package | 8/34 | 0/34 |
| CC import of Rust package | unmeasured | 0/34 |
| Override copy, differing version YAML | 1/27 | 0/27 |
| jobs32 cp32_mp_copy, Rust rows against 11 Rails rows | 12 | 11 |
| jobs32 cp32_mp_copy, passing cases | 0/1 | 1/1 |
| G4, restore the extra page assignment save | 1/1 clean | 0/1 mutated |

The importer replaces the current version after resolving HTML links.
It reloads the module locks and timestamps and skips association
callbacks, preserving earlier assignment placeholders. The course
version omits the request user, graded topic versions follow Rails'
save order, and imported override dates share their own zone object.
A group-less Mastery Paths page still gets a second assignment
version when override visibility actually changes.

## Evidence

The wave 32 CC exporter harness and the override seed used the same
restored databases for Rails and Rust workers on internal networks.
Full and selective package comparisons found no differing entries.
The version comparison keyed rows by model, ID and version number
and compared YAML including order and aliases, normalizing only
generated assignment LTI UUIDs and their optional YAML quotes.

The jobs32 harness replayed one queued snapshot twice in Rails and
once in Rust, comparing database, Redis and local fake effects.
All 67 tables passed. A separate comparison covered all 11 version
payloads because the two Rails runs generate different LTI UUIDs.
G4 restored the unconditional save on adding an override and the
same job gate caught 12 rows against 11. Logs and SQL snapshots
are in `/scratch/wave34/importer-versions/`.

## Remaining differences

No version differences remain in these cases. The full copy and
Rails-package import comparisons each went from six differing tables
to five, with three HTTP body differences and matching statuses.
Rust-package import also had five and three. Generated assignment
LTI IDs, attachment checksums and association timestamps, and Kaltura
failure details in error reports and failed jobs are outside version
serialization. Assignment, discussion and file GETs still differ.
The override replay went from three tables to two (assignments and
attachments), with two response differences on assignments and pages.

The two focused canvas-web tests passed. The write-safety check found
zero fallbacks after writes.
