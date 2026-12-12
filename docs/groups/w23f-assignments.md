# Wave 23 finisher: assignments, slot 6

Landed the wave 23 assignments draft as one piece: 7f3e2c7945a.
It was not split, because its changes in assignments, grading
and the discussion stream only build together (lesson 11).
`Fallback(` lines in the assignments paths (`routes/assignments*`,
`db/assignments_*`) went from 178 to 140. Write safety went down
by 2 post-write fallbacks in `pages.rs`, and the patch adds none.
No proxied assignment reasons were in cp22 before or after.

The patch covers date validation, quiz and topic saves,
annotations, checkpoint propagation, duplicate and alignment
retries, late policy, editor errors, menu tools and rubric
ownership.

## Gates
- Gate 1: 103 of 103 writes (full row diffs) and 40 of 40 pages
  match Rails, all served by Rust. This held on the first build
  and again after the rebase onto 27504965fa6. The only
  differences are the random file UUIDs.
- Gate 2, Rust mode: 36 files from wave 23 (1,459 examples) plus
  61 of the other 94 files (1,305 examples). The 61 are the files
  whose cp22 traffic reaches a changed handler. I skipped files
  that only hit wiki or quiz `date_details`, files that only hit
  the plain index once, and files with no assignment traffic.
  The failures were flakes:
  - Gradebook grade detail failed 6 examples. All 6 passed on
    rerun.
  - The RCE ctrl-f9 examples (`rce_next_spec.rb:1069` and
    `:1084`) fail intermittently on the cp22 binary as well, and
    their requests reach no assignment code.
  - The module selective release failure from wave 23 also fails
    in Rails.
- Gate 4 passed in wave 23 (disabled quiz message mutant).

## Left (140 sites)
LTI launches, localized templates, moderation, regrading,
broadcasts, destroy cascades and checkpoint creation. There is
no leftover patch.
