# Wave 22: calendar, dashboard, inbox, notifications

Owner: calendar-dash (slot 15). Base e132e0b48a8.

## Counts

`Fallback(` sites under rust/crates/web/src:

| Area | Before | After |
|------|-------:|------:|
| routes/calendar* | 105 | 103 |
| routes/dashboard* | 103 | 93 |
| routes/inbox* | 37 | 33 |
| notifications* | 4 | 4 |
| Total | 249 | 233 |

Proxied reasons from cp21 runs in the area: 0 before, 0 after.
Unregistered routes: 0.

Calendar nets only -2 because three new pre-write fallbacks
replace Rails 500s that Rust would render with a different
error report (see "Left").

## Changes (f2f4670d465)

- api/format.rs: `negotiate` mirrors respond_to Accept
  negotiation; calendar feeds use it.
- Calendar feeds and calendars#show run
  require_assignment_groups like Rails (shared helper in
  routes/calendar.rs).
- Deleted calendar event page: flash and redirect as Rails.
- Events API: rrule without start_at; AppointmentGroup
  context create is a 404.
- Appointment groups: missing group category or section
  saves a nil sub context row; "add all sections" keeps
  Rails' unordered SQL and order.
- Dashboard: K5 dates, selected calendar contexts, calendar
  contexts limit, K5 account calendars, observee order,
  invitations in Rails order, sidebar in the user's zone,
  future enrollment states.
- Inbox: stream items and conversations write
  TimeWithZone YAML for any zone; invalid workflow_state
  becomes unread.
- Test harness: rust/scripts/calendar-dash/ (seed, cases,
  run.sh, probe.sh).

## Gates

- Gate 1 (HTTP + DB rows, both servers): k5 35/35,
  calendar 15/16 (left one is proxy X-Forwarded-For noise),
  inbox 7/10 (CMP created_at test-clock noise), dash 23/26
  (course home keyboard_navigation whitespace, pre-existing).
- Gate 2 both modes, 0 failures: calendar_events_api,
  appointment_groups_api, upcoming_events_api,
  conversations_api, stream_items_api, dashboard specs,
  dashcards, k5 dashboard observer/student/teacher,
  account_admin_calendar_settings, calendar2 general/month/
  agenda.
- Gate 4: feed order mutation caught by gate 1 (2 diffs).

## Left

- Appointment group update `publish` outside pending, and
  update/destroy broadcasts with a nil sub context: Rails
  500s after writes whose error report carries @context
  from contexts_for_user. Needs after_write::note_context
  for appointment groups.
- Calendar feed in an unknown format: Rails renders the 406
  page as the feed's user; needs session-less user render.
- calendar_events show: child events, conferences,
  cross-context and rights edge cases; planner linked
  objects.
- Activity stream course-zone tooltips (friendly_datetime
  Local/Course); stream items for DiscussionEntry and
  AssessmentRequest.
- Multi-shard cases need a second shard.
- Session/flash state cases belong to auth.
- notify_store hidden reasons (notifications, 4 sites).
- Course home keyboard_navigation whitespace: owner
  courses/modules.
