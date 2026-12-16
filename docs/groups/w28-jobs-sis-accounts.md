# SIS, account and identity jobs

The registry grew from zero to 26 handlers in this area. The remaining
Rails work is listed below. No new dependency or direct proxy was added.
Touched paths contained zero `Fallback(` sites before and after.

- Inventory bcda5decb32 and dd4713ef4df. Shared file checks 4d839d60347.
- 902a42c278d implements 12 handlers for accounts, users, Microsoft mappings,
  reports, favorites, merge follow-ups and mobile tokens. 19b06e1ea16 adds
  the two Horizon callbacks under the disabled OSS clients. b2ced037966
  covers the association and grading-standard periodic callbacks.
- 79b390e51ba covers three caches, two grading jobs, two bulk user actions
  and SIS error CSVs. This change adds two institutional tag cascades.

Rails invoked actual queued jobs and rolled back their effects. Rust replayed
18 jobs over 29 tables on slot 15. Favorite sequence IDs were excluded and
the database-clock submission timestamp was checked within the run window.
Four web replays covered eight jobs including Redis, file contents, versions,
progress and follow-up jobs. Wrong report ID and bulk action mutations failed
as expected. These were job checks. No HTTP gate 4 mutation was run.
Across 309 examples Rust passed all and Rails had one Selenium timeout.
All 1,122 owned enqueues matched. Attachment#infer_encoding outside this
scope differed by one. Counts cover four spec files only.

Rails still handles SIS import, diff, cleanup and restore workflows, report
generation and runners, and Microsoft sync state transitions. These need the
importer, plugin runners and Graph sync engine. Global lookups are disabled.
Only the default single-shard configuration was tested.
