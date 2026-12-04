# w16 notify-a (slot 10)

2026-12-04. Base 81a20ae83fb. Log: /scratch/wave16-leftovers/notify-a/LOG.md.

## Starting point
The shared pipeline already existed: `db/notify_store.rs` (`plan`: recipients,
default policies, frequencies; `write`: policies, staged `messages_<yyyy>_<ww>`
rows and `DeliverWorker` jobs) and `web/notifications.rs` (email layout, footer,
per-notification renderers). It came from waves 14 and 15. So this wave wired
more broadcast families onto it instead of writing a second one. Each family
plans before its first write, renders after the save, and falls back only
for shapes it does not model.

## What changed
- `cb6b0c2b80a` calendar events: New Event Created on API create (single,
  daily/weekly duplicates) and on HTML/JSON `calendar_events#create`.
  `calendar_events#update` (HTML) reuses the API's Event Date Changed plan.
  Also: an event with no dates keeps `all_day` nil, as
  `populate_all_day_flag` does (Rust wrote false).
- `4927a2551b9` appointment groups: Appointment Group Published on create with
  `publish`. Recipients are the students and observers of the course
  (`course_students_and_observers_by_date`). Shared: the
  `appointment_group_published` renderer and `date_string(..., :no_words)`.
- `9bce5626479` reservations: Appointment Reserved By User (to the instructors,
  when a student reserves for themselves) and Reserved For User (to the student,
  when an instructor reserves for them). These messages come after the
  messages for any canceled reservations. Shared: the `appointment_reserved`
  renderer.
- Gate harness: `rust/scripts/notify-a/` (`run_gate.sh NAME`; twin fixtures;
  HTTP plus messages, policies and jobs rows; `heap_order` check).

## Gates (slot 10, release musl builds)
- Gate 1:
  - cal_create: 12 cases, 12/12 DB rows identical (3,780 lines). The HTTP cases
    are 11/12. The miss is the `calendar_events#update` HTML JSON body, whose
    key order differs (`events_web.rs`). This already happened before this
    change, on every Rust-served update. The `.json` URL proxies ("non-numeric
    id").
  - ag_publish: 6/6, DB rows identical (1,019 lines). Messages are compared
    sorted by recipient. Both servers write them in users heap order
    (DelayedNotification's `User.where`, no ORDER BY). The `heap_order` check
    shows that each side follows its own heap order.
  - reserve: 5/5, DB rows identical (503 lines). Covered: logged out,
    already-reserved 400, and cancel_existing.
- Gate 2 (check-suite ids, external vs rust, 0 failures in each):
  calendar_events_api (269, twice), calendar2_event_create (42),
  calendar2_general (15), appointment_groups_api (47),
  calendar2_new_scheduler (9, twice), calendar2_new_scheduler_teacher (9) and
  calendar2_scheduler_student (6, twice).
- Gate 4 (own target `/scratch/cargo/notify-a-neg`, New Event Created send
  dropped): the HTTP results stay the same, but the DB diff fails with 1,896
  missing message and job lines.
- write-safety `check.py`: 0 after each change.

## Counts
`git grep -i -E 'Fallback\([^)]*notif'`: 134 before, 136 after. In
calendar/ + notifications.rs, `Fallback(` is 281 before and 288 after. The counts
went up because each blanket refusal (one per action, taken whenever the
notification row existed) became a few narrow refusals for the shapes not
ported. Those shapes are series, child events, non-course contexts, group
signups, several courses, sub contexts, observers and non-UTC recipients.
The measure that moved is what gets served: course event create/update,
appointment group publish and reservations now go through Rust with
notifications on.

## Left, and why
- Of the 134 grep hits, about 50 are not broadcasts: notification
  preferences (graphql `ops_w16_notif` 25, `users/notifications` 3), account
  notification admin pages (21) and `close_notification`.
- Broadcast families not ported yet:
  - discussion entries and topics (`New Discussion Entry`, Announcement Reply;
    REST and GraphQL). They need `subscribers`, mentions, `html_to_simple_html`
    with links, `author_email_address` and the reply-to setting.
  - grading (`submissions_grading`: 4 sites, plus feed types that write
    stream items, which `plan` refuses).
  - enrollments and invitations (Registration-category templates, which `plan`
    refuses).
  - assignments and overrides (feed types), conferences, groups, wiki pages
    and quizzes (`notify_of_update` variants).
  - appointment group update and delete.
  Each one is a template port plus its recipient rules, done the same way as
  above.
- No check-suite spec reaches these paths with notification rows (cp16
  proxied none of them), so gate 1 fixtures are the only coverage.
