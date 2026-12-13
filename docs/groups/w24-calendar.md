# Wave 24: calendar, inbox and notifications

Slot 15. Paths: `routes/calendar*`, `routes/inbox*`, `notifications*.rs`.

## Result

`Fallback(` sites in these paths: 59 before, 29 after. Proxied
requests in the check suite: 0 before, 0 after.

Ported:

- The rrule gem's expansion (0.8.0) in `calendar/rrule.rs`: option
  parsing, filters, frequencies, BYSETPOS, wall-time advance and the
  401-limit check, with the controller's 400 and 500 cases.
- Create and update time zones: `time_zone_edited`, the user's zone,
  then UTC, and `edited_in_zone` (`CalTz::known`, `known_or_utc`, `edited_in`).
- Id and sis lookups through `api::find` (`integral_id_for`, `sis_key`).
- Appointment group context order (course heap order), Link headers,
  the timetable events job YAML, and the series notification line.

## Gates

- Gate 1: `rust/scripts/calendar-w24/run.sh ids` 189/189 and
  `run.sh rrule` 80/80 on the final binary.
- Gate 2: all 16 calendar, appointment group, conversations,
  K5 dates, admin calendar and announcement spec files pass in
  both modes.
- Gate 4: mutation "skip the first rrule date" gave 25/80.

## What is left (29) and its owner

- web conferences, 14 (events_api 5, events_web 2, json 4, pages 3):
  groups_collab.
- multi-shard ids, 5 (pages 2, calendar.rs 1, inbox 2): shell/auth.
- assignment due dates set from the calendar, 2: assignments
  (`update_for_calendar`).
- json participants invariant, 3: unreachable, kept as guards.
- feed `html_to_text`, 1, and notifications `html_to_simple_html`, 1: a11y.
- notifications notify_store plan pass-throughs, 2: notify_store.
- `tz.rs` `resolve`, 1: kept for callers in other areas.
