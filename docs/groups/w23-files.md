# Wave 23 files, slot 13

- 3c4380549b3 excludes the asset access log plugin from navigation checks.
- e2d5da0adca serves inline file views with CSRF, permissions, module progress and access logs. It shares signed link, location, submission and quiz checks with previews and downloads. It also schedules media processing, saves Horizon durations, and handles RCE file URL errors.
- The HTTP probe now compares actual public DB snapshots. Previously it passed the database name to the dump parser.
- Area `Fallback(` count **226 → 191** from d6b92e350f3. Files and storage went from 203 to 168. Migrations stayed at 23. No missing registered actions.
- cp22 in-suite file proxies **1 → 0** in the rerun. Outside the suite **0 → 0** by inventory. The media download route belongs to users.

## Checks

- Gate 1 matched 90/90, all Rust, including valid and invalid CSRF, denied and anonymous callers. Gate 4 changed the inline response and both probes failed, then the clean binary passed.
- Gate 2 ran 3,194 examples in 60 files per mode. Rails failed one grade detail example. Rust failed 32 initially, all passed on rerun, including a whole new_files_spec rerun after Chrome lost its frame.
- 21,031 Rust requests and zero proxies. The original SpeedGrader example passed twice but did not emit its asynchronous POST with valid CSRF in these runs. The direct probe exercised that POST including a missing file.
- Write safety flagged only three existing bookmarks sites in the worker base.

## Left at coordinator wrap-up

- Files owns folder copy and validation, file HTML and lock variants, assessment contexts, uploads and callbacks, attachment association edge cases, media and caption validation. The 50-case media baseline and ungated draft are in /scratch/wave23/files (media-base.log and ungated-media.patch). The build stopped in the queue. Rebuild and gate from scratch before using it.
- Files also owns migration selection, export cleanup, offline pages, question banks and cross-root subscriptions. No migration edits landed.
- Auth owns non-API token login and session handling. Shell owns HTML errors after a write. Configured Kaltura, InstFS, nonlocal storage, Canvadocs and Bedrock need service integrations.

| UTC on 2026-12-12 | Area Ruby lines including comments | Rust tree diff including probes | Main waits |
| --- | --- | --- | --- |
| 05:10–15:45 | 4,892 files and 7,579 migrations | +1,717 / −954 | Cargo queue and Selenium |
