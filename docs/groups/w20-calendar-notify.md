# w20 calendar-notify (slot 15)

**Ported** (e9e2e910a55 "calendar: course/group calendars, AG broadcasts").
The power cut stopped this commit before it landed (its guard failed at
00:31 on Dec 9). The landing worker merged it onto rust-port that afternoon,
adding `now` to a `plan_assignment` caller that a523a8e831e had added in
`assignments/date_details.rs`. That caller checks `course_active_now` first,
so its behavior is unchanged. The gates below ran on the worker's own tree.
- GET /courses/:id/calendar, /groups/:id/calendar (calendars#show in the course or group shell); unregistered before
- the 5 `notification: dashboard feed type` proxies (calendar PUT/DELETE/reserve/create, pages PUT): a stream item is written only for `types_to_show_in_feed`
- broadcasts: appointment group deleted/updated, appointment_deleted_for_user (plus canceled_by_user to observers), new-event/date-changed for group events, observers on calendar and assignment broadcasts, no assignment broadcast in a concluded course
- web calendar event descriptions sanitized with attachment associations; HTML descriptions rewritten on calendar_events#show
- parity fixes found by gate 1: `updating_user=` user_id fill (series front half, delete, AG slots), group `updated_at` on slot state changes, nil `all_day` on reservations, reservation error `url`, email layout blank line without a footer link

**Gates** (gate profile, slot 15):
1. rust/scripts/calendar-notify (cases.py, seed_feed.rb, seed_asg_concluded.rb): feed 20/22, ag 14/14, web 9/9, pages 10/10, asgc 12/12. Allowed: the 2 feed misses are wiki page `versions.yaml` key order on PUT /api/v1/courses/:id/pages/:url (pages area, not touched here). Harness: notify-c/diff.py now VACUUMs before each restore, else heap order (and so `User.where(id:)` recipient order) differs per restore.
2. 22 check-suite files, 857 examples (calendar_events/appointment_groups/conferences/pages/wiki_pages API, calendar2_* selenium, conference_spec, assignment_edit_spec). Rails-only: 1 failure (calendar2_month_spec peer review InvalidDatesError, spec setup). Rust: same, plus calendar2_sidebar_spec:188 once (reads text before render; 5/5 passes on rerun).
3. 12 of those files rerun with the server log kept: 6,464 requests to these routes, 6,464 served="rust", 0 proxied.
4. gate4.sh with AG destroy's deleted notice inverted: ag 11/14 (the 3 DELETE ag cases).

**Counts** (on rust-port, before and after e9e2e910a55): `Fallback(` calendar 227 -> 218, notifications.rs 23 -> 21, conf_writes.rs 41 -> 40. Proxied in area: 5 -> 0.

**Left, and why**:
- broadcasts for AG sub-contexts (sections, group sets), multi-course groups, group-signup appointments (calendar broadcast notifications x15): uncommon shapes, no check-suite traffic
- assignment broadcasts in a course with its own locale: needs translated templates
- assignment overrides/checkpoints/peer reviews, GraphQL discussion mentions, enrollments, conferences, groups, wiki pages, quizzes broadcasts; update_from_series: not started (deadline)
- grade_student: submissions worker
- 3 `api_user_content HTML rewrite` JSON sites: invariant guards for events load_render_data didn't prerender

| | |
|---|---|
| start / end (UTC) | 2026-12-08 14:15 / see LOG.md |
| Rust lines | +839 / -231 over 10 files |
| shared layer | notify_store (feed check, participants with observers, course_concluded, group facts), notifications.rs (layout, render_by, renderers), calendar_rows (context_feed_code, fill_calendar_event_user) |
| slowed by | build slots starved for 3h+ before the FIFO cargo-slot fix; commit lock held 2h+ |
