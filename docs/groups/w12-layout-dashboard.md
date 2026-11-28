# Wave 12 slot 2: layout-dashboard
Untimed run over `page/layout.rs`, `routes/dashboard*` and `routes/calendar*`.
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
| Pass 3: `3b7f1488326` (shared), `8c20d3b8036` | calendar event create/update with a `web_conference` (11; wc_write_diff 11/11; 410 examples both modes) | 11 |
| Pass 2: `9202a9bfb90` `9480a83cf1b` `6767b4a84e5` `bb6c87f3a10` (shared), `bd0895521f8` | activity_stream submission items, observer 401 pages, invalid feed page, `due_at` via the calendar, event `web_conference` JSON, course `/todo` quizzes; test-mode UTC default zone in `course_json` | 14 |
## Fallback
- Real blockers: calendar broadcast notifications (5, no Message/BroadcastPolicy port). Lists Rails builds without ORDER BY: `appointment_groups/:id/groups` (5), two or more dashboard invitations, several `current_groups` on the calendar. BigBlueButton recordings and plugin calls. The Web Conference Invitation notification. `conferences#create` with `calendar_event=1` is slot 18's handler, portable on the pass 3 save.
## Gates
- Gate 1 (`rust/scripts/layout-dashboard/*_diff.py 2`, final binary): all same. feed 10/10, show 10/10, stream 4/4, reserve 6/6, rrule 5/5, ag_update 6/6, ag_slot 4/4, ag_users 6/6, timetable 5/5, tail 11/11, invitations 4/4, conference 1/1, cards session 2/2.
- Gate 2 (build rebased on `97ecce2f8a8`, 32 check-suite files, both modes): 867 examples each. One failure per mode was a flake: rust `calendar2_agenda_spec` stale element (a different example each run, 26/26 on rerun), external `dashcards_spec:299` (22/22 on rerun). After rebasing onto `e71281b42dc`: dashboard, recent_activity, dashcards, sidebar, stream_items, calendar2_general passed in both modes.
- Pass 2 (rebased on `217adfd19aa`): p2 7/7, wc_json 6/6 (participant ids compared as sets: Rails plucks them without ORDER BY), feed 11/11, todo_quiz 6/6; 9 spec files, 531 examples each mode, 0 failures.
- Gate 3 (final run): 11,800 requests served by Rust and 60 fallbacks, none of them a ported reason. Gate 4: forcing the description into a locked Atom entry failed `calendar_events_api_spec.rb:5711`.
## Cost
| Start / end (UTC) | Ruby covered (route-groups.md) | Rust added | Shared-layer changes | Slowed by |
|---|---|---|---|---|
| 11-27 16:18 / 11-28 16:30 | calendar 6,755 + dashboard 3,781 lines | +6,662 / -546 (code +4,600 / -510; rest is gate scripts) | `accounts/notifications.rs` takes `&Ctx`; serializer due labels and test-mode zone; `session.rs` flags; `render_unauthorized_no_context`; `update_for_calendar`; course todo Accept | 10-14 min release builds through the shared build slot; two flaky selenium files; commit lock waits |
