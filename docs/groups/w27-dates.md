# Wave 27 dates

Slot 5. The assigned literal `Fallback(` count in `web-core/src/time_parse.rs`
went from 1 at 8b588caee19 to 0. No new crates.

## Changes

- e852d6d1f2e adds historical date cases to the HTTP and DB comparison.
- ca23c69c26b introduces `canvas_db::civil_date`. Ruby Date counts Julian days
  across the Italian calendar reform, skipping October 5–14, 1582. PostgreSQL
  DATE stores the written fields on the proleptic Gregorian calendar.
  Keeping those conversions separate preserves Julian leap days in arithmetic
  and lets PostgreSQL reject dates it cannot store.
- e73a2ca12c8 uses civil dates for blackout rows, pace calculations, recurrence
  tables and serializers. The RRule generator handles pre-reform day offsets,
  the year cutoff, and invalid argument errors. The shared POSIX zone rules
  use a 400-year cycle beyond the TZif transition table.
- 7a63a35fa90 retains the actual year separately from the clock used by
  chrono. Offsets, daylight saving rules, PostgreSQL bounds, BC notation,
  job timestamps, version snapshots, HTML and JSON use the appropriate
  year. The time parser now has just the Ruby exception case. The query,
  attendance, calendar, grading and quiz changes build together.

## Evidence

Logs and scripts are in `/scratch/wave27/dates`. The original failure is in
`red.result`. Rails probes for historical recurrences are in `rr2.log`.

- Gate 1 uses the `historical_dates` variant in `rust/scripts/w25-other`.
  It compares responses and public-schema database changes from a restored
  snapshot, including a nonmember and a logged-out caller. The first 57
  matched (`g1b.log`). Additional cases found a missing sign-padding digit
  in Psych, CSV disposition and authorization differences, and lost
  end-of-day precision in quizzes. PostgreSQL keeps six fractional digits
  while SimplyVersioned sees all nine. The final run in
  `g1e.log` matched all 72 cases. All were served by Rust.
- Gate 2 uses the check-suite example IDs for each selected file on both
  servers. The 7 pacing and calendar files passed all 358 examples. The
  additional 41 files ran 829 examples. Rails had one upload failure.
  Two Selenium failures in the Rust run passed on rerunning both entire
  files (51 examples). The wrapper printed a shell error after writing
  all 41 summaries. The 26 query and enrollment files passed all 1,245
  examples in both modes. The last 31 files ran 1,119 examples per mode.
  Both had one failure in the same wiki edit dialog focus assertion
  (`wiki_page_accessibility_spec.rb`). The 895 accounts, courses and
  users API examples passed again on the final Rust build. The saved
  server logs for that rerun show 989 Rust requests and zero proxies.
- Gate 4 shifted each blackout date by one day. The control failed on
  262143-01-01 versus 262143-01-02 (`negative.log`). The patch was reverted.
  The 13 focused tests in `unit4.log` include the route table, parser corpus,
  BCE job year, PostgreSQL boundary, reform, and pacing tests.
- Merged concurrent shard, quiz page format, and YAML loader changes.
  The final build and focused tests used base 5fe12a78a4f.

## Limits

Ruby can represent arbitrarily large years. This port covers the finite
PostgreSQL DATE and TIMESTAMP ranges. Civil dates and Psych fields use i32
years and parsed times use i64. Some pre-existing, non-propagating attribute
casts still project to chrono-backed columns through explicit adapters.
This includes quiz submission deadline calculations that need a chrono
instant for the hard lock. Those paths can still lose out-of-range values.
