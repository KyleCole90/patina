# Calendar, dashboard and inbox, wave 23

## Landed

- `7a6df29b0f4` uses gate_db for notification fixture snapshots and restores.
- `c8a34828649` preserves appointment group writes, broadcast failures and
  error context on republish, update and destroy.
- `4a2d6fee888` aligns section order and event ownership in shared DB helpers.
- `e9a5ac86d63` selects the first collaborative group by ID for observer overrides.
- `606229a3dd4` shares discussion section visibility with recipient checks.

From `d6b92e350f3` to rust-port at wrap-up, literal `Fallback(` counts
went from 103 to 94 in calendar, 93 to 92 in dashboard, 33 to 33 in inbox
and 4 to 4 in notifications. Total 233 to 223. The dashboard removal was
another worker's `8ab457899a0`. This worker removed nine. Both cp22 runs
had zero area proxies and no unregistered area route was found. No full
checkpoint rerun. The 43 completed Rust spec files had 5,712 area
requests and zero proxies, including 464 appointment requests on rerun.

Appointment errors matched Rails HTTP and full DB rows in 31/31 cases.
Gate 4 changed republish from 500 to 200 and passed after reversion.
The 21 appointment suite files passed all 413 external examples. Rust
first hit three stale agenda elements. The mounted readiness wait passed
26/26 on both servers. The repeat suite had one unrelated upload race
that passed all 35 examples on both servers with a check-mark wait.
Observer overrides matched 7/7. The safety scan matched the baseline
of three bookmarks findings.

## Left at coordinator stop

Partial work is saved in `/scratch/wave23/calendar-dash/unfinished.patch`
against the SHA in `unfinished-base`, with gate cases and seeds. Three
Selenium wait patches are alongside it. None of those patches landed.
The draft reached 114 sites. It still needs a build and both gates before
landing. External completed 124 files (2,438 examples, one observer
feedback failure). Rust completed 43 files (1,175 examples, the upload
race and a stale recurring agenda element). The recurring wait needs
both modes. Another eight shared files were identified but never run.
The last complete comparison batch matched 395/399. Follow-up confirmed
upcoming dates and widget headers. Malformed YAML still hit the shared
Psych fallback. The new limited student sidebar case differed and the
final adjustment was unbuilt. See LOG.md and gate logs in the same folder.

- Calendar-dash owns remaining event pages, timetable and event writes,
  feeds, dashboard streams, planner, to-do and sidebar rendering, recipient
  visibility, delayed messaging and inbox serialization. Resume the patch
  and recheck merged upstream helpers. Preserve guards on missing context
  and malformed records until Rails error and DB parity are verified.
- Auth and shell own session, cross-shard IDs, shared error rendering,
  locale and YAML support. Shell also owns conference services. Discussions
  owns user-content rewriting and section data for announcements. Groups
  owns the HTML sanitizer. Calendar-dash owns notification integration.
- Assignments and grading own overrides, checkpoints, peer reviews, module
  progression and moderated counts. Quizzes owns quiz serialization facts,
  courses owns enrollment and feedback helpers, and pages-k5 owns chrome.
