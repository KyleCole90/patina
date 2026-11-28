# Wave 12: groups-collab (slot 18)

**Ported** (cp11 requests moved):
- `dafdf4c4d83`: collaborations#destroy, DELETE and POST `_method=delete`, for courses and groups (15). collaborations#show's Google Docs OAuth redirect (2). group_category `create_group_count`, through a port of ActiveSupport `singularize` that is unit-tested against Rails output (6). groups#create `invitees` (4).
- `2869dd88563`: conferences#create for Wimba and BigBlueButton (16 of 17), the Wimba #close (1), and a group activity_stream that has items (2).
- `e1f230ce421`: the one-hit tail. This covers Rails' validation-error bodies (public→private, sis id taken, account self-signup, mixed-section restrict, tag limit), `sis_group_category_id` on category update, group update `members` (2), bookmarked conferences#for_user (2), account-group users (3), the group 401 pages (show, roster, conferences, collaborations) and the course groups 401, the concluded-course redirect and teacher view (2), groups#show upcoming events (2), and GET /groups (1).
- `51b02ee3855` (shared-layer, backwards-compatible): `courses/tabs.rs` `group_tabs_values`; the group roster route passes headers.
- `19af4c93faa`: `group_json` `include[]=tabs` (1).

**Gate 1** (`rust/scripts/groups-collab/w12/`; twin fixtures where a request writes, DB rows diffed): collab 13/13, categories 9/9, invitees 3/3, conferences 11/11, activity_stream 5/5, tail 24/24, tabs 3/3. DB state was identical in every run. Allowed differences: conference participant id lists are compared as sets (Rails plucks them without ORDER BY). HTML is compared entity-decoded and cut before the layout trailer, because the shared layout writes `/` as `&#x2f;` and appends an empty `Object.assign(ENV, {})`. Rust JSON responses never set `X-Canvas-User-Id` or rewrite the session cookie, a server-wide gap.
**Gate 2** (`both-modes.sh`, check-suite ids). Rust mode passed every example in every run: collaborations 15/15; categories, people and groups 157/157; collaborations, groups_student and manage_new_groups 38/38; conferences, BBB, dashboard, groups_api, stream_items and groups_pages_student 271/271; tail (groups_api, group_categories_api, diff tags, conferences_api, groups_student, groups_pages_student and teacher) 383/383; collaborations_student and groups_pages_student 64/64; groups_api, tabs_api and groups_pages_student 207/207. The only failures were in external (Rails-only) mode: people_spec:608, manage_new_groups_spec:244, and groups_api_spec[1:37:1:14, 1:37:1:1:1:1, 1:37:1:1:2:1] (file uploads). One run is void: my script had restarted the servers without `USE_OPTIMIZED_JS`, so it was rerun.
**Gate 3**: in each gate-2 run, my area's remaining fallbacks are only the blockers below.
**Gate 4**: making `create_groups` create one group too few fails group_categories_api_spec :264, :320 and :332. Reverted.

**Blockers.**
- Nondeterministic in Rails: `assign_unassigned_members` (10), which shuffles members and enqueues a notification job per member.
- External plugin or service: the BigBlueButton index, join and close (5+), which call the BBB API; `active?` on a conference with no time limit, which asks the plugin; `recording_ready` (3), whose spec stubs `WebConference.plugins` in-process, so Rails 500s too.
- Work that depends on another area's code:
  - SubmissionLifecycleManager, slot 13: membership create and destroy (13), and the diff-tag membership create with overrides (1).
  - Slot 2: the stream-item HTML renderer that `groups#show stream items` needs (4) is inline in `dashboard_stream_items`. Calendar-event writes (`web_conference create`, `calendar_event update`, the serializer, and conferences#create with `calendar_event=1`) live in `calendar/events_api.rs`.
  - Slot 11: UserList v1 with user creation, for `groups#invite` (3).
  - Slot 17: `process_incoming_html_content`, for `preview_html` (3).
  - Slot 3: nav `tab_enabled` disagrees with Rails' `tabs_available` for the new-collaborations tab (1).
- Still a fallback but not hit by the check suite: account-group `users` with an admin viewer, which needs a non-course context in the shared user serializer.

| Cost | |
|---|---|
| Wall clock | 15:25Z to about 01:00Z (next day) |
| Ruby lines (route-groups.md) | 7,567 (4,640 code) |
| Rust lines added | +2,834 / -106 in `rust/crates` (5 code commits) |
| Commits | `dafdf4c4d83`, `2869dd88563`, `e1f230ce421`, `51b02ee3855`, `19af4c93faa`, and this report |
| Shared-layer changes | `51b02ee3855` (`courses/tabs.rs`, `courses.rs` mod visibility, `courses/extra_actions.rs`). It also calls the existing `render_activity_stream`, `render_course_unauthorized` and `redirect_302` without changing them |
| Slowed by | release builds took 20 to 60 minutes each under the 6-slot limiter, and two were killed by memory pressure (exit 144) |
