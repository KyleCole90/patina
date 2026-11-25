# Wave 6: dashboard-calendar (slot 9)

Gemini's run was cut off by a quota error about 3.5h in. Opus took over 08:57 UTC, stopped
porting 10:57, finished gates 13:45. The shared tree didn't build (others' files): private worktrees.

Leftovers: kept the calendar notification narrowing, but slot and appointment-group destroys
cascade to "Appointment Deleted For User" and AG update can delete slots, so those keep the broad
check. Kept auto-subscribed `/calendar2` account calendars, observer override dates, POST
`_method`, sidebar teacher To Do/Coming Up, widget dashboard (plus a named fallback for the
flag-allowed-but-off state). Restored the classic "observer dashboard" fallback
(da_calendar_dashboard:113), added "peer review sub assignments" (dashboard_coming_up:101,115).
Discarded unwired `calendar/feeds.rs` (909 lines, feed auth unverified); copy in
`/scratch/wave6-cancelled/dashboard-calendar/`. Commits d501f280319, e79a9350b15, 0564d798603; no shared code, no new deps.

Gate 3, cp5 count -> final run on HEAD + these commits (1331 of 1633 requests served by Rust):
- `widget or educator dashboard` 218 -> 0, but 207 now stop at page-shell's `layout feature flag`
  (`page/layout.rs` refuses those layouts). Net 0 moved until page-shell ports that layout.
- `dashboard_sidebar teacher todo/coming up` 35 -> 0 (11 hit narrower reasons: moderated grading 6,
  checkpoints 3, peer review sub assignments 2).
- `complex calendar_event update` 37 -> 8; `web_conference create` 29 -> 0; auto-sub 2 -> 0;
  unregistered POST `_method` 19 -> 2 (`planner_note validation error`).
- API-only reasons (notifications 21, pagination 5, observer overrides 11): calendar_events_api ran
  269/269 in rust on an earlier build whose log wasn't kept; not recounted.

Gates:
1. calendar http_diff 168/168 reads, 24/24 writes; dashboard 156/156 reads, 36/37 writes, 11/12
   HTML. Both diffs predate this work and no check-suite request hits them: DELETE
   `/dashboard/ignore_stream_item` with a bearer token (Rails 302, Rust 401); admin sidebar
   new-course form (`utf8` input, hint parens). Widget HTML matches only because both are Rails.
2. Final build, rust: 309/309 (widget_dashboard 164, dashboard 36, teacher 16, sidebar 9, coming_up 7,
   da_calendar_dashboard 16, calendar2_other_calendars 19, event_create 42). Earlier builds:
   calendar_events_api 269/269, all calendar2_* files, peer_reviews 30/30, discussions_overrides 7/7.
   Not ours: appointment_groups_api [1:32:2:1] (cp5 rust-only); agenda:250,291 and
   scheduler_teacher:41 (selenium flakes, pass external); dashboard_observer:147 (cp5 external-only).
3. Above. 4. Dropping the auto-subscribe filter in `calendar/pages.rs` fails calendar2_other_calendars:119; reverted.

Remaining: page-shell layout for widget/educator dashboards; calendar_events#new/edit rce_js_env
(18); web_conference/AppointmentGroup event updates (8); feeds (17); sidebar moderated grading and
checkpoints; classic observer dashboard.
