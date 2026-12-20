# Wave 33 course files

## Scope

* ed1cf2f0e22 adds the hidden-folder InstFS job, captures the fake's multipart uploads and checks their contents.
* 10948f6cd8d preserves attachment and folder clone metadata, order, media tracks, text encoding, thumbnail callbacks and file associations. Course copies use file references for readable attachments and leave inaccessible links alone. Stored internal links no longer gain a UUID verifier. New Quizzes can use an asset map generated with the API's mapping code.
* The converter reads the blueprint XML path, includes empty Canvas extension fields, writes UTC millisecond dates, and still reads older ISO dates. Generated JSON follows Rails escaping and uses the job's temporary directory. InstFS receives the upload path and media type separately from the stored file metadata.

## Verification

I ran the wave 32 CC exporter and jobs-tail-2 harnesses from restored snapshots on isolated networks. The slot was 1. The run logs and comparison scripts are in `/scratch/wave33/importer-files`. The baseline server was built at 6a90405dc60. Other importer workers also changed shared tables between the baseline and final run.

* Before the patch, copy differed on 25 file rows and import on 11, including generated files. The final comparison found 0 differing file rows in both scenarios. See `semantic4.log`, `semantic.py`, `files-4.log` and `cc-4.log`.
* The unfiltered DB comparison went from 25 to 6 tables for copy and 24 to 6 for import. Both had three HTTP body differences, with matching status codes. The final harness restores both databases before each side and compacts the empty attachments table before each restore. Without this, physical order differed on some runs and Rails’ unordered source association allocated different clone IDs. Rust also reads that association without ordering.
* The jobs gate went from 1/3 to 3/3. The baseline template was 3,211 bytes against Rails' 3,399 and the InstFS overview was 1,523 against 1,611. The original gate sometimes skipped those sizes when two Rails runs disagreed. With the new gate each run must match its own stored size and MD5 or InstFS SHA-512. It compares the two Rails uploads with Rust, including multipart path, MIME type and every extracted member, replacing only random directory suffixes and export numbers. This also catches a payload change when the raw fake state varies between Rails runs.
* Gate 4 removed the destination attachment's cloned item ID in the Rust insert path. The real InstFS copy gate failed 0/1 on `attachments[4].cloned_item_id` (Rails 1, Rust NULL). The script reverted and rebuilt. See `g4.log` and `mutgate.log`.
* Gate-profile check and build passed for canvas-server and canvas-jobs. Two focused canvas-web tests passed for conversion and link rewriting before the final shared-file merge. The final merged build passed all three jobs cases (`jobs-4.log`, `uploads-4.log`). Template size was 3,399 on both sides. The final InstFS overview was 1,611 on Rails and 1,613 on Rust. One extra random character occurred in two paths. The byte comparison after replacing the random path components was exact.
* No new fallbacks. The touched Rust files have 0 before and 0 after. Write safety found 0 fallbacks after writes. No spec edits.

## Remaining scope

The raw CC gate remains red. The four generated attachment rows on copy and three on import differ in archive metadata, JSON key order or temporary paths. The CC Rails drain calls `running_job` directly and lacks the per-job TMPDIR used by `configure_for_job` in the jobs gate. I verified each size and MD5 against its stored bytes, extracted nested ZIPs, and compared the full JSON objects after replacing the validated temporary directory. The other attachment fields matched after excluding generated UUIDs. Association timestamps come from PostgreSQL NOW() and differ across runs. Both thumbnail URLs use the correct attachment ID and that row’s generated UUID.

The other raw tables are assignments, versions_0, error_reports and failed_jobs. Assignment and discussion responses contain generated LTI context IDs and signed parameters. Both workers recorded the same missing Kaltura configuration error with different language backtraces. No live Kaltura service was used. The file gates cover same-shard course copy and cartridge import. They do not establish cross-shard asset-map parity.
