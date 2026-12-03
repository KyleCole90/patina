# w16 calendar-a (slot 12)

2026-12-03 17:00 to 22:50 UTC. Log: /scratch/wave16-leftovers/calendar-a/LOG.md.

**Fallback( sites in routes/calendar (+ calendar.rs): 289 before (c5f1a63fe3e), 282 after.**
The site count barely moves because the refusals now share one `form_refused` path.
The measure that moved is the pages gate: **53 of 147 calendar page requests served by Rust before, 141 after** (tools off).

## What changed
- `c6cb16e746e` shared: `page::error_pages::not_found_in_context`. It renders the 404 page for a `RecordNotFound` raised
  after `@context` was set: the context's layout, the `js_env` from the `before_action`s, and the crumbs cleared.
  quizzes-a has a local copy in `routes/quizzes/not_found.rs` that could move to this helper.
- `fa4d28a890f` calendar pages (`routes/calendar/pages.rs`), checked against Rails probes:
  - Logged out: every calendar page (calendars#show, calendar_events new/edit/show, appointment_groups#edit) gets
    `serve_user`'s `/login` redirect with the warning flash. Rails sends it even for missing courses.
  - Missing course: `page_course_id`'s 404 page. Missing event on new, edit and show, in course, group, account
    or user contexts: the 404 in the context's layout, with `rce_js_env` set on new and edit.
  - Refused new, edit and show: the 401 page. It carries the `rce_js_env` Rails set first, plus conference types
    on new. A user context gets the layout's `current_context` (`/about` for yourself, `/users` for another user).
  - Account events need `manage_account_calendar_events` for `:create` and `:update_content`, as the model says.
    The port checked `manage_calendar` before.
  - calendars#show drops an `include_contexts` course the user can't read before it creates default assignment
    groups and before it computes `SHOW_CHECKPOINTS`. Before this change, Rust created an assignment group in an
    unreadable course. A new default group now recomputes scores inline, as `assignments#index` does. This fixes
    the missing score and score_metadata rows.

## Gates
- Gate 1 (`rust/scripts/calendar-a/pages_diff.py`, a calendar copy of page-tools' gate: HTTP, ENV, HTML and DB rows
  for admin, sub-admin, teacher, TA, student, observer and logged out): **147/147 with tools off (141 served by
  Rust) and 147/147 with tools on (99 served by Rust)**. The baseline was 145/147, with 53 served by Rust.
- Gate 2 (check-suite ids, external vs rust): all 15 `spec/selenium/calendar` files and `da_calendar_dashboard`.
  Every file passes in both modes except two:
  - `calendar2_month[:388]` fails in both modes (the known Rails-alone failure).
  - `calendar2_agenda[:217]` failed once in rust mode with the selenium client's `URI::InvalidURIError`, then
    passed 26/26 on a rerun.
- Gate 4 (`/scratch/cargo/w16-calendar-a-neg`, every refusal rendered as the 404): 117/147, with 30 diffs.
- write-safety check.py: 0 flags.

## Left, and why
- About 280 sites. Almost all are one-off reasons that the check suite doesn't reach (cp16 proxied no calendar
  requests):
  - Broadcast notifications on web and appointment-group writes (19).
  - Non-ISO timestamps, which need a port of `Time.zone.parse` (10).
  - "no site admin" (6; Rails creates the account lazily, and this is shared with 74 other sites).
  - set_course_timetable shapes, ICU sorts of non-ASCII names, and feed edge cases.
- On these pages:
  - An event from another course on `/courses/:id/calendar_events/:ev/edit` still goes to Rails. Rails authorizes
    it against that course's rights.
  - A user-context 401 page with top-navigation tools still goes to Rails, because the shared layout only spots a
    user `@context` through `current_context`.
  - appointment_groups#edit refusals still go to Rails, because `@context` is the user's first context with no
    ORDER BY.
- The web create, update and destroy paths (events_web.rs) still proxy logged-out, missing-context and HTML 401
  cases. They are non-GET, and the page helpers don't cover them.
