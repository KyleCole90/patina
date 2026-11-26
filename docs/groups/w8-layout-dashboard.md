# Wave 8 slot 2: layout-dashboard

Timeboxed run, 10:29 UTC to 13:37 UTC on 2026-11-26.

## Targets done
| Target | Commit | Requests moved (cp7) |
|---|---|---|
| `calendar_events#new`/`#edit rce_js_env HTML` for course contexts: rce_js_env, empty `conferences.conference_types`, `CALENDAR_EVENT`/`CALENDAR`/`K5_ACCOUNT`, Rails' crumbs | `448d90af86c` | 23 of 42 served by Rust in gate 2 |
| `planner_note validation error`: create/update return Rails' 400 `note.errors` body for a blank title or todo_date | `c40a1349ffa` | 1 of 6 (5 left, see below) |

## Gates
- Gate 1, `rust/scripts/layout-dashboard/http_diff.sh` (`ONLY_CAL=1` runs only the new cases): 22/22 identical. Covers a teacher, an admin, a student, a concluded teacher and an anonymous user, on new and edit, a `title` param, `return_to`, an event from another course, and 10 planner-note error bodies, including a refused `course_id` and another user's note (404).
- Gate 2 (`SLOT=2`, external vs rust): calendar2_event_create_spec plus calendar2_recurring_events_spec, 93/93 check-suite ids pass in both modes. calendar2_with_planner_notes_spec: 15/15 pass in both modes.
- Gate 3: on new/edit, 23 `served="rust"`. The remaining fallbacks are `form non-course context` (8, `/users/:id/calendar_events/new`), `return_to or web_conference` (8), `user locale, time zone or pronouns` (6, shared shell), and gate 1's refused users. On planner notes, 206 requests were served by Rust overall, and 5 were `planner_note todo_date cast`.
- Gate 4 (negative control) was not run, for lack of time.

## Left (largest first)
- calendar_events form: user context (`manage_calendar` on the user) and `return_to` (needs `clean_return_to`), 16 requests in total.
- `public calendar iCal/Atom feed` (17): needs the ICS/Atom writers, assignment overrides and appointment data. This was too big for the timebox.
- `activity_stream api_user_content` (13): blocked on a shared api_user_content rewriter, which slot 10 owns.
- `planner_note todo_date cast` (5): the calendar UI posts a todo_date that only Rails' lenient `Time.zone.parse` accepts. It falls back rather than guessing.
- Complex calendar update (19), the CanvasSanitize area (19), observer dashboard (9), planner feedback_data (9).

## Notes
- Security: new/edit check `:create`/`:update_content` the way Rails does (course `manage_calendar`). Edit also requires the event to be an active, non-child event in the route's course. Anything else falls back, so Rails renders its 401.
- I changed no shared files. Builds came from the private worktree /scratch/wt/w8-ld, because other workers' WIP in the shared checkout does not compile.
- Commit queueing: each commit-paths run took 30 to 60 minutes of HEAD-moved retries, and two runs hit the background time limit and had to be restarted.
