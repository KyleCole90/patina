# Account report and Microsoft sync jobs

The Rust worker now handles five job tags in this area. Touched
paths have zero `Fallback(` sites before and after. No proxy was added.

- 7facb89e73e inventories the jobs. edee18a81ce moves ZIP lock ownership.
- 46e109149ac runs full and partial sync, including delayed steps.
- 52d96f24220 shares account plugin settings and SIS lookups.
- d855a02c896 shares all 20 console exporters with queued reports and
  implements the grade runners. One registration claims all types.
- 7edf5148dc5 queues `run_report` with the synchronous keyword. Rails raised
  NoMethodError for the old web payload, which Rust still accepts.

Slot 12 replayed 53 jobs in 18 cases from identical PostgreSQL snapshots.
The legacy payload used the Rails synchronous job as its reference.
All public rows matched after normalizing clocks, job IDs, random names
and UUIDs. CSV sizes and hashes matched, as did ZIP members, notification
bodies, follow-up payloads, strands and delays. The isolated Graph double
matched requests through group and team creation, membership updates and
partial sync. Token fetch counts differed because Rust caches per job.
Wrong report ID and partial-to-full mutations both failed comparison.

With the Rails worker stopped, ten Rails spec files ran 388 examples with
zero failures and one pending sharding example. The Rust gates used the
console worker. They covered English on one shard and local files.
Other locales, cross-shard execution, every export option and Graph error
or throttling variant remain unverified. No live services were contacted.
Evidence and replay scripts are in `/scratch/wave28/jobs-reports-msync`.
