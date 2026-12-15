# Wave 26 course and enrollment writes

All 28 direct `Fallback(` sites in the assigned paths are gone. At `4a8bbeffaa5`, course writes had 12, extra actions had 11 and enrollment routes had five. The brief listed 29. The earlier notification commit `6b244ea1881` had already removed the offer invitation guard counted in the wave 25 report. The parent course module and other course files belong to courses-home. No new crates.

## Commits

- `70ac3e52564` adds HTTP and full database comparisons to the wave 25 harness.
- `7c4ce77ea36` handles section deletion callbacks, API and web formats, localized section errors and copying an eligible login on self-enrollment. The login lookup checks site-admin trust, active logins, delegated authentication and unique IDs.
- `828858395ca` preserves the optional student-view path parameter and course context in error reports.
- `6aaaa982845` applies account and root moves, remaps roles, preserves audit records and versions on mixed updates, releases mastery-path content and syncs homeroom participation. It also handles invitations, invalid copy options and test-student resets with graded work and multiple sections.
- `4940ed4cc2b` shares course roster service rendering with groups. The query respects group membership and service visibility. Anonymous visits redirect before the cache-buster callback.

## Verification

- Run `scripts/w25-courses-writes/run.sh` separately for `all`, `wave26`, `more`, `extra`, `supplement` and `missing_role` with the slot and binary set. The six sets cover 42, 14, 11, 10, nine and one requests respectively. All 87 matched on the merged build. The comparisons include full public-schema dumps, permission errors and signed-out users. `scripts/served.py` identified all 87 as Rust responses.
- The recorded traffic identified 31 check-suite files. The seven initial files cover 788 examples. Another 21 files cover 696 examples, and three group and people files cover 178 examples. Rails passed all 1,662. Rust initially counted four instead of three broken links in `course_settings_spec.rb:812`. The complete 54-example file passed in both modes on rerun. The other files passed. The first successful roster run and the 28 other files logged 5,702 example-tagged requests served by Rust, with zero proxy hits. After `7728283072c` landed, I rebuilt on that commit and reran all 87 comparisons plus the three roster files. Their 178 examples passed again with 1,354 requests served by Rust and zero proxy hits.
- Four route table tests passed. The write-safety scan reported no findings in the edited paths. Gate 4 skipped a rejected enrollment during section destruction. The HTTP response still matched, but the diff caught the enrollment, its state and the user timestamp. The mutation was reverted.
- Local notes and logs are under `/scratch/wave26/courses-writes` on the worker host.

## Scope and cost

Work began 2026-12-14 18:29 UTC and ended 2026-12-15 17:23 UTC. The full courses and enrollment groups span 14,775 and 3,136 Ruby and ERB lines respectively in the route inventory. These changes cover their write paths and group services. The five commits added 834 Rust lines and removed 387. Most elapsed time went to the shared build queue, commit guards and coordinating the shared roster code.
