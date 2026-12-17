# SIS import and restore jobs

Slot 15, single PostgreSQL server. The worker now claims the account,
legacy batch, parallel segment, batch-end and restore methods. The
handlers use the web registry provided by jobs-core because they need
the attachment store, account cache and enrollment callbacks. Both the
worker and server register that registry. No HTTP handler changed. The
touched paths had zero `Fallback(` occurrences before and after, and no
new direct proxies.

| Commit | Change |
| --- | --- |
| 1e1c894fa8c | Enqueue inventory and frequency in the SIS sample |
| 4eaf240bfc0 | Lock CSV dependencies |
| 27d617dd415 | Header dispatch, CSV parsing and keyed diff |
| 4fd5408e846 | Restore filters, progress, enrollment callbacks and state recalculation |
| 2bde5db5517 | Archive processing, batch statistics, accounts, terms, groups, memberships and grade results |
| 7098d6aac6b | Users, logins, admins, observers and SIS ID changes |
| 54e60d3e56e | Courses, abstract courses, sections, cross-listing, enrollments and after-commit callbacks |
| ad191445244 | Worker registration, parallel scheduling, term cleanup, thresholds and tags |

## Evidence

The gate profile passed checks for canvas-web and canvas-server, the web
library test build, the server build and the write-safety scan. Three CSV
tests passed. Both Rails and Rust passed 49 examples in sis_imports_api,
sis_import_errors_api and account_admin_sis_imports. The Rails worker
was stopped. The final Rust log had 123 Rust responses, zero proxied
responses and zero unregistered hits. A delayed_jobs insert trigger
counted the same jobs in both samples.

| Job | Inserts per sample |
| --- | ---: |
| SisBatch.process_all_for_account | 39 |
| SisBatch#restore_states_for_batch | 1 |
| Account.invalidate_inherited_caches | 4 |
| User#update_root_account_ids | 98 |

The sample exercises enqueueing. Separate tests ran the actual job
bodies through the worker. All ten import replays passed, comparing
27 or 30 public tables, including rollback data, messages, attachments,
parallel importers and both job tables. They covered all 22 CSV types.
The 18-batch run included a remaster, a changed row, a new row, a
missing row and two warnings. Additional fixtures exercised the
identity and course subsets, grade results, six tag types, cleanup
of enrollments, sections and courses, a zero-percent abort threshold,
a queued 55-row import, its completion and a 105-row import with two
segments and a separate batch-end job. The queued job comparison
includes the YAML handler, priority, attempts, strand and run time.

The restore replay matched four jobs across 16 tables, covering
undelete-only, unconclude-only, batch-mode and full restore. Changing
the persisted unconclude filter made the test fail. Turning off batch
mode for the enrollment cleanup also failed as expected on the
enrollment's SIS batch ID. The clean replays passed again.

Generated identifiers and credential fields are compared by shape,
including hash cost parameters. Database-clock timestamps are checked
against the replay window. Error file bytes are compared, and generated
ZIPs are checked by entry name and uncompressed bytes because their
headers differ. The test verifies stored file digests.

## Replay

Use a disposable numbered test database. Run
`rust/scripts/w28-jobs-sis-import/import.rb` via Rails runner with
`SIS_FILES` set to the comma-separated fixture names plus `seed`.
Save the public schema data and sequence positions with gate_db.
Run the same script with `resume` in place of `seed`, appending its
output to the first run. Running outside a wrapping transaction is
important for the observer enrollment and the deferred jobs. Add
`drain` to invoke queued segments and cleanup. For example, use
`parallel,split,end_work,seed` then `parallel,split,end_work,resume,drain`.

Restore that seed and put the original FILE records identified by
INPUT under the local attachment store, using each eight-digit ID
split into two groups of four. Set CANVAS_ROOT, CANVAS_RUST_TEST_DATABASE_URL
and SIS_IMPORT_ORACLE to the local store root, slot URL and combined
output. Run the ignored canvas-web library test
`import_matches_rails_rows_and_files` with one test thread. For restore,
use the separate restore.rb fixture and SIS_RESTORE_ORACLE with
`restore_filters_preserve_unselected_changes_until_full_restore`.
Local logs and seed helpers are under /scratch/wave28/jobs-sis-import.

## Limits

No separate Rails job is required for the tested flows. This does not
establish parity for every option. The two-server fixture needs a
second database, server mapping and foreign schema. It was outside
the single-slot setup. Cross-root login resolution, global lookup
synchronization, temporary enrollment pairings and external integrations
remain incomplete. The fixture uses local files. ZIP extraction is
bounded by CanvasUnzip limits but buffers entries in memory. Production
retry timing, permanent-failure diagnostics, cache effects, notification
delivery, multi-term cleanup and concurrent worker races have not been
verified by this sample. The restore error path does not reproduce a
Ruby exception backtrace.
