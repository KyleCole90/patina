# w16 routes-calendar-groups-comms (slot 2)

## Filtered list
142 unregistered or param-only routes for the 11 controllers (group_memberships and notification_preferences had none). 38 dropped because the action isn't defined and has no template: announcements create/destroy/edit/new/update (18), calendar_events#index (4), communication_channels edit/new/show/update (5), groups#edit, alerts edit/index/new/show (8), group_categories edit/new. **104 kept.**

## Ported: 19 of 104
| commit | routes |
|---|---|
| `da59f6085f7` | `GET /inbox`, `GET /conversations/{unread,starred,sent,archived}`, `GET /conversations/batches`, `POST /conversations/mark_all_as_read`, `GET/PUT/PATCH/DELETE /conversations/:id`, `POST /conversations/:id/{add_message,add_recipients,remove_messages}` (14) |
| `e0aa54418cf` | `GET /appointment_groups`, `GET /appointment_groups/:id`, `GET /course_sections/:id/calendar_events/:id`, `GET /courses/:id/groups/:id`, `GET /accounts/:id/groups/:id` (5) |

Named fallbacks kept inside these: logged-out or 404 on a web conversation path, `event_id` on appointment group show, an appointment group in several of the user's courses or tied on `start_at`, course group pages without exactly one active enrollment, account users on account group pages, non-plain section events.

Findings: Rails drops every option from these conversation redirects (`/conversations?`), and logged-in non-XHR answers are `no-store`. The already ported `/groups/:id` rendered a head `CANVAS_COOKIE_CONSENT_STATE` script that Rails doesn't (Rails calls `js_env` from the view); fixed in `e0aa54418cf`.

## Gates
- Gate 1 (`rust/scripts/routes-calendar-groups-comms/run.sh <set>`; every set includes an unauthorized user and a logged-out case): redirects 47/47, conversations 46/46 (writes reseed per side and compare `conversation_participants`/`conversation_messages` rows), groupshow 23/24. The one left is the already ported `/groups/:id`, where Rails disagrees with itself on group JSON key order. Masked: seed-time timestamps (the seed runs on the real clock) and the ErrorReport id in a 500 that both sides return.
- Gate 2 (external vs rust): conversations_api 140 ex, 2 failures in both; appointment_groups_api 48/0 both; selenium conversations 20/0 both; groups_navigation 4/0, groups_student 22/0, groups_teacher 43/0 both; calendar2_scheduler_teacher 1/0 both; groups_api 124, 5 failures in both. calendar2_scheduler_student failed once with Rust (selenium client `URI::InvalidURIError` on an element id); two reruns with Rust: 6/0.
- Gate 4: with the appointment group read check removed, 2 cases (students on an unpublished group) diverge (45/47). Reverted.
- Route table test passes.

## Left: 85
- Feeds (`groups#public_feed`, `conversations#public_feed`, 4): need the inbox's `contexts_for` and `load_all_contexts` names, plus topic lock checks.
- Writes on web paths: calendar_events create/update/destroy (12), groups create/update/destroy/add_user/remove_user (14), group_categories create/update/destroy/import (16), announcements: none left, communication_channels destroy/reset_bounce_count/bulk reports (8), context undelete (4).
- HTML pages: calendar_events show/new/edit for groups and users (5), groups new/members/unassigned_members (6), context roster_user/usage/object_snippet (4), communication_channels index/confirm (2), accept_invitation (1).
No route was blocked by an unported dependency; they were left for time.

## Cost
UTC 2026-12-01 12:20 to about 19:30. Rust lines added: about 430 (git diff --stat over the two commits). Shared-layer changes: none outside my controllers' files; `groups_collab/pages.rs` `group_show_page` takes two new arguments. Slowed by release builds (30 to 60 min each under load) and the commit queue.
