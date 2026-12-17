# Wave 28 grading jobs

## Scope and ownership

The [inventory](w28-jobs-grading-inventory.md) records grading producers and the second pass over cross-domain enqueue sites. A frequency of `?` means the check suite did not establish a count. In test mode, many `delay_if_production` calls dispatch inline. Their queued cases were created explicitly through the Rails delayed job API.

Grading jobs with only database dependencies run in the native registry. Jobs needing the web services use the web worker registry. Both receive the Rails handler and the worker clock. No HTTP routes were added.

## Landings

| Change | Scope | Literal `Fallback` calls before → after |
| --- | --- | --- |
| 0b3434d7b35 | Grading producer inventory | 0 → 0 |
| fe9dd976f57 | Assignment and score callbacks, quiz counts and background progress | 0 → 0 |
| 29e7f07e9de | Submission word counts, regrading and bulk writes | 0 → 0 |
| 1c750e73e39 | Grading web services, modules, overrides and exports | 0 → 0 |
| d098bc59f17 | Grading periods, standards and outcome correction | 0 → 0 |
| f7a690a73fa | Grading, alert and outcome service handlers | 0 → 0 |
| e43fb0a58e9 | Keep one owner for the two account regrade jobs in the SIS registry | 0 → 0 |
| 8d5a05a01d1 | Shared outcome callbacks and version writer | 0 → 0 |
| cf2105a2439 | Cross-domain producer inventory | 0 → 0 |
| ffcaa3e6171 | Worker file store for attachment encoding | 0 → 0 |
| b69bb7705b0 | Shared gradebook and rubric writes | 0 → 0 |
| 7aa786ed8c5 | Shared quiz grading and report writers | 0 → 0 |
| e537ad23076 | Save one brand configuration with the shared asset writer | 0 → 0 |
| 14299d8aec6 | Outcome result and live assessment writes | 0 → 0 |
| 3e88fe4684c | Submission plagiarism callbacks | 0 → 0 |
| 2baeaaa7b48 | Share group assignment and conference invitations | 0 → 0 |
| e67a17788d4 | Share scheduled publication and pacing helpers | 0 → 0 |
| 2d1e97718ab | Run scheduled grade and comment publication jobs | 0 → 0 |
| 196ea273c41 | Share external tool migration and lookup logic | 0 → 0 |
| 25704b3019a | Share discussion publication and insight callbacks | 0 → 0 |
| 1fb353acae5 | Share enrollment saves and deferred user touches | 0 → 0 |
| 59706e2e2c7 | Run queued accessibility scans and statistics | 0 → 0 |
| b37529bf298 | Keep extended dates in scheduled assignment alerts | 0 → 0 |
| 9452a3dafe7 | Run deferred grading and course callbacks in Rust | 0 → 0 |

## Verification

Slot 17 ran each Rails case from an isolated database seed. The harness saved the queued state, ran the Rails worker, restored the queued state, then ran Rust against the same rows under the same clock. The initial native cases exercised the queue, handler parser, dispatch and job destruction directly. Later comparisons used the central worker. Two Rails runs established which generated identifiers and runtime metadata vary. The comparisons include changed tables, progress, messages and follow-up queue rows. File checks include the gradebook and custom column CSV bytes. Configured service cases used private fixture endpoints.

An intentional reversal of the assignment SIS flag produced exactly one differing field in the comparison. The clean rebuild passed after reverting that change. The comparison used one build target throughout.

The first three paired check-suite runs passed 358 examples in eight files, 799 in eleven files and 298 in six files in each mode. These are counts per run. They include Selenium, quiz statistics, submissions and discussion APIs, outcomes, rubrics, gradebook uploads, Turnitin and Canvadoc.

The broader suite selected 1,875 examples in 38 files. All passed on Rust. The external Rails run had one URI error when Selenium clicked an element while leaving the wiki edit page. All 19 examples in that file passed on an external rerun without changes to the tests. The paired suite includes module publication, enrollment creation, provider APIs, group assignments, conferences, pages, accessibility checks and course pacing.

The brand worker produced the same 3,101 CSS bytes, 2,986 JavaScript bytes and 2,953 JSON bytes as Rails. The service checks used isolated HTTP servers for outcomes, grade passback, document submission, plagiarism and ticketing. Export and upload comparisons included the ZIP members and the stored attachment metadata.

A further 740 examples across ten files passed on Rails. On Rust the shared database restarted during the course scan spec, which had 17 failures. A wiki modal focus assertion also failed. After merging the enrollment changes, all 266 examples in the enrollment, scan and wiki files passed in both modes without test edits. After merging the extended date changes, all 107 examples across four assignment and quiz date files passed in both modes. A suggested wiki focus wait remains outside the repository.

The worker matrix exercised 284 queued jobs across 150 seeds, including the five service cases. Of the 184 distinct tags, 177 belong to this registry and its conditional services, five to SIS and two to migration. Every listed tag had a replay. The matrix passed on build 11. On builds 12 and 13, one course scan assigned the same set of numeric IDs in a different resource order. Matching by resource gave identical scan rows and issue references. Three standalone Rust repeats and four Rails runs agreed on every raw table. This ordering may vary on another database.

The final replay with the scan cases first passed 149 of 150 comparisons, including the scan and all five service cases. One gradebook upload listed original submissions in a different order. Both implementations sort by descending update time and the affected rows had identical timestamps. The complete gradebook matched when keyed by assignment and user. Four standalone repeats passed without sorting the comparison or changing the code.

The final server and worker harness passed the gate-profile Cargo check and build. The grading registry and CSV unit tests passed. The write-safety check ran before each landing. No crates were added.

## Coverage limits

The worker tests used one shard. They do not establish production behavior for a multi-shard provider migration, a remote file store or a configured third-party service beyond the captured requests. Unconfigured LiveEvents and web snapshots register conditionally. The production dispatch path for custom LiveEvents or CutyCapt configurations still needs a provider. Routing in this change does not claim those configurations.

The jobs-misc worker received the unowned-site inventory, the 184-tag test list and three additional drafts for AI provisioning, LTI platform notifications and course progress events. The latter three are outside this implementation. The SIS registry owns enrollment state recalculation as well as the institutional tag and account regrade jobs. The migration registry owns brand file generation and attachment encoding. The grading replay includes these dependencies.
