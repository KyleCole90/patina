# Calendar, dashboard and inbox, wave 23 finisher

This finisher landed the wave 23 worker's `unfinished.patch` in three
gated pieces. It ran on slot 15 from 17:00 to 23:15 UTC on 12-12.

## Landed

- `8dd0b153569` calendar: event pages, child and series writes,
  timetables, feeds and assignment moves. Shared changes:
  `assignment_json_for`, `RestLead::Calendar`, the atom format for
  error reports, and the feed user on the 500 page. A missing feed user
  now returns `AFTER_WRITE` (the plain 500), not `NOT_FOUND`.
- `4cb157f9807` inbox: recipients, restricted and delayed replies,
  auto responses and discussion recipients.
- `099175fc932` dashboard: sidebar, coming up, streams, planner items
  and notes, Horizon and limited dashboards, and the Link header that
  `after_write` keeps.

## Counts

| Path | Before (84f58edb5d3) | After |
|---|---|---|
| routes/calendar | 91 | 46 |
| routes/dashboard | 91 | 54 |
| routes/inbox, inbox.rs | 33 | 6 |
| notifications.rs | 4 | 4 |
| Total | 219 | 110 |

## Gates

- Gate 1: 30 case sets on the first build matched 586 of 591 requests.
  Three of the five misses were heap-order flakes in section broadcast
  message IDs. On rerun, `event_files` matched 18/18 and
  `event_changes` 36/36. Two `inbox_edges` cases differed. The
  `common_courses` role order comes from Rails `group_concat` with no
  ORDER BY. A malformed generated message hits the shared Psych YAML
  proxy, which is the same at HEAD. The 14 dashboard sets ran again on
  the rebased build and matched 215 of 215, with 0 proxies.
- Gate 2, rust mode: calendar passed 34/34 files and inbox 12/12 files.
  Two flakes each passed both modes on rerun: the observer undated
  sidebar case (14/14) and the message-students-who dialog (24/24).
  Dashboard ran 86 files and 1,896 examples. Its one failure,
  `dashboard_observer_spec.rb:322`, also fails on Rails alone. The
  Rails baseline is the wave 23 worker's same-day external run.
- Gate 4: one mutation per piece (atom feed title, auto-response body,
  linked planner note title). The mutant matched only 18/24 feed_edges,
  9/13 inbox_options and 32/40 planner_edges. The reverted tree rebuilt.
- Write-safety: same as the HEAD baseline (127 findings, none new).
- Gate 3 is incomplete: the Rust server log for gate 2 was lost when the
  slot server restarted, so only gate-1 proxy counts exist.

## Left

There is no leftover patch. The 110 remaining sites have named reasons.
Web conference serializers and writes belong to shell. Multi-shard
sites belong to auth and shell. `api_user_content` rewriting belongs to
discussions. Sub-assignment and peer-review parent facts belong to
assignments and grading. The page views service, todo quiz rows and
grading counts (temporary or moderated) are calendar-dash's. The
malformed-YAML proxy is the shared Psych path, which shell owns. The
worker's agenda, recurring and upload wait patches were not needed.
