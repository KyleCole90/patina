# Wave 12 slot 2: layout-dashboard

Untimed run, 2026-11-27 16:18 UTC to 2026-11-28 14:05 UTC. Area: `page/layout.rs`, `routes/dashboard*`, `routes/calendar*`.

## Ported (commits, cp11 requests moved)
| Commits | What | cp11 |
|---|---|---|
| `9452b28e64b` `d367d8e25c1` `fc2c6be25f0` `428b0a4b36e` `a5498f8f2b6` | iCal and Atom public feeds (`html_to_text` port, feed rows) | 14 |
| `d93de5c1e5f` `e564015a39c` | `users/self/todo`: ungraded quizzes and bookmark paging; planner account calendars | 11 |
| `a1ee326dd6a` | planner peer reviews | 6 |
| `fdd18321ae4` (shared) `08b0e0720a3` | dashboard global announcements | 3 |
| `1900d5760d7` (shared) `e65cf5e2b22` | sidebar: checkpoints, peer review sub assignments, moderation, override due dates | 14 |
| `0f4b0602afa` (shared `session.rs`) | microfrontend overrides become session page state | 4 |
| `a41a32b98c7` | observer override dates, calendar2 groups and extra courses, todo grading counts and sis ids | 11 |
| `363467f2aca` | stream items: section-specific topics (`visible_for?`) and conversations; ICU sort; cards ignore page state | 7 |
| `79e03453512` | timetables, BYSETPOS rrules, group reservations, appointment slot edits, `assignment_` delete 404 | 13 |
| `ee8cca60f3b` | `calendar_events#show` page, section/user event edit page, appointment group context update, users `context_code` | 6 |
| `b510a712138` (shared `session.rs`) `c681736d022` | dashboard invitations, live conferences elsewhere, extra `group_` include_contexts | 4 |

## Fallback (real blockers)
- Calendar broadcast notifications (5): no Message/BroadcastPolicy port exists.
- Lists Rails builds without ORDER BY: `appointment_groups/:id/groups` (5), two or more dashboard invitations, more than one `current_groups` on the calendar.
- `activity_stream` submission items and `asset_type=Submission` (5): need `submission_json` comments (submissions serializer, slot 6).
- `web_conference*` (15) and conference plugin types on the calendar pages: web conferences area (slot 18).
- Assignment `due_at` through the calendar API (1): Assignment save side effects (assignments area).
- Course `/todo` ungraded quizzes (2): the caller is in `courses/misc.rs` (courses, slot 9). Unauthorized feed and sidebar HTML (2): generic unauthorized page (page-auth/page-shell).

## Gates
- Gate 1 (`rust/scripts/layout-dashboard/*_diff.py 2`, final binary): all same. feed 10/10, show 10/10, stream 4/4, reserve 6/6, rrule 5/5, ag_update 6/6, ag_slot 4/4, ag_users 6/6, timetable 5/5, tail 11/11, invitations 4/4, conference 1/1, cards session 2/2.
- Gate 2 (build rebased on `97ecce2f8a8`, 32 check-suite files, both modes): 867 examples each. One failure per mode was a flake: rust `calendar2_agenda_spec` stale element (a different example each run, 26/26 on rerun), external `dashcards_spec:299` (22/22 on rerun). After rebasing onto `e71281b42dc`: dashboard, recent_activity, dashcards, sidebar, stream_items, calendar2_general passed in both modes.
- Gate 3 (final run): 11,800 requests served by Rust and 60 fallbacks, none of them a ported reason. Gate 4: forcing the description into a locked Atom entry failed `calendar_events_api_spec.rb:5711`.

## Cost
| Start / end (UTC) | Ruby covered (route-groups.md) | Rust added | Shared-layer changes | Slowed by |
|---|---|---|---|---|
| 11-27 16:18 / 11-28 14:05 | calendar 6,755 + dashboard 3,781 lines | +6,074 / -498 (code +4,296 / -489; rest is gate scripts) | `accounts/notifications.rs` takes `&Ctx`; serializer due labels; `session.rs` page-state and `enrollment_uuid` flags | 10-14 min release builds through the shared build slot; two flaky selenium files; commit lock waits |
