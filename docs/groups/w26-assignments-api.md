# Wave 26 assignments API

Slot 1. The create/update API, parse_id, and the linked-content and
duplicate paths below have no remaining literal `Fallback(` calls. No
new crates. The original paths below are relative to web/src/routes.

| Original file or function | Before | After |
| --- | ---: | ---: |
| assignments/api_crud.rs | 41 | 0 |
| assignments.rs parse_id | 1 | 0 |
| assignments/submittable.rs | 7 | 0 |
| assignments/duplicate.rs | 3 | 0 |
| modules/duplicate_content.rs | 1 | 0 |

Counts follow each commit against its parent so concurrent work is
excluded. assignments.rs as a whole went from 2 to 1 in this work.
The assignments-pages worker removed the remaining VersionError
conversion site in 6b8ca7127cb.
Other edited files with existing sites had no count change.
Those were assignments/checkpoint_dates (6), assignments/checkpoints
(4), discussions/topics (20), graphql/ops_wave7 (3), quizzes/common
(1) and web/src/notifications (4). All other edited Rust files went
from zero to zero.

## Changes and comparisons

The runner in rust/scripts/w26-assignments-api compares both HTTP
responses and restored database rows, including logged-out and denied
requests. All final comparisons used native Rust. The negative controls
used the gate profile and were reverted before submission.

- 4df21035d2b implemented SIS and date handling, moderation, plagiarism,
  overrides, closed grading periods, linked quiz and topic saves, peer
  reviews, destruction and duplicate children. api_crud went from 41
  to 24. The first probe proxied 51 of 61 cases and had two native
  differences. All 61 matched after the change, plus the discussion
  create case. Changing closed-period settings broke exactly one of 61.
- 04b5e37a3d2 added tool tags, New Quizzes, LTI 1.3 line items with
  existing results, processor sync, grade export, migrated reports
  and notification delivery. api_crud went from 24 to 7. The initial
  probes proxied 17 of 31 tool cases, 5 of 7 report cases and 6 of 8
  notification cases. All 99 combined cases and 8 notification cases
  matched after merging the other calendar, discussion, quiz and
  notification edits. Omitting a tag changed rows despite a 201.
- 542651d8854 handled processor history, plagiarism and module copies,
  New Quizzes duplication, media, Canvadocs and outcome cloning.
  api_crud went from 7 to 5. The initial probe proxied 11 of 19.
  All 19 matched after merging the shared changes. Omitting processors
  changed the history and processor rows despite a 200. The probes
  used private fake providers, including malformed and 503 replies.
  Notification and copy runs reset user heap statistics so the same
  recipients receive the same row IDs on both servers. Attachment
  comparisons mask the random 40-character verifier.
- a3cf77cd761 finished the remaining five api_crud sites and one linked
  quiz site. Conditional-release pages can omit the assignment group.
  Saving a parent can publish its checkpoint pair. A type change
  detaches the old submittable while keeping quizzes with questions
  and discussions with replies. The early linked-content probe
  proxied 14 of 17. After the split and again after merging
  the peer review and page-link changes, all 22 cases matched. Removing
  the page assignment link changed both the page and its version even
  with a 201 response.

## Browser and API regression checks

- The initial 36 files had 1,110 examples per mode. Rails failed a
  graded-discussion navigation example and a SpeedGrader example.
  Both Rust failures passed on full-file retry (69 examples). A later
  run lost the Selenium frame after a stale element. All six affected
  files passed in a new session (193 examples).
- The export file added 68 examples. Both failed Rust files from
  the 1,178-example run passed on retry (94 examples). After merging
  shared edits, the 12 affected files passed again (531 examples).
- Eight more module and page files added 568 passing Rails examples.
  The 45-file Rust run had 1,746 examples and two failures. The
  module deletion Selenium URI error reproduced on Rails. The New
  Quizzes test read an override before it was saved. The coordinator
  landed the wait in 50df1e57870. Both files passed together on Rust
  (161 examples) with the wait, and only the module failure recurred
  on Rails. The original Rust run served 14,799 requests with no proxy.
- The final 37-file run passed 1,178 examples on Rails. Rust served
  11,204 requests without proxying. One example checked for the course
  end error before it rendered. The seven files covering the merged
  changes ran 221 examples with 2,061 native requests and no proxy.
  The first attempt to wait nested a finder inside a retry, and another
  example read the default time before the edit settled. The corrected
  test waits on the field text and values. That file passed all 22
  examples on each server with the corrected spec mounted. The coordinator
  landed the waits in 2ccfacd6eaf.

The write-safety check found no new issues in these paths. Pre-split
runs reported 78 then 77 unrelated findings. After the split the default
router scan reported zero. Passing rust/crates/web-core/src explicitly
reported six unrelated findings in page/error_pages.rs, page/feed_problem.rs
and page/mod.rs. No remaining sites in the assigned area.

Gate logs and the exact file lists are under
`/scratch/wave26/assignments-api/` (full4, full7, notify7, recheck9,
children12, mut12, external10, rust11, rust12 and r12c-*).
