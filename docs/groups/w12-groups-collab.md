# Wave 12: groups-collab (slot 18)

**Ported** (cp11 requests moved): `dafdf4c4d83` collaborations#destroy, DELETE and POST `_method=delete`, course + group (15); collaborations#show, the Google Docs no-service OAuth redirect (part of 2); group_category `create_group_count` through a port of ActiveSupport `singularize`, unit-tested against Rails output (6); groups#create `invitees`, hash or JSON array (4). `2869dd88563` conferences#create, Wimba + BigBlueButton, course + group: settings YAML, participants, the author's stream item, `as_json` + permissions (16 of 17 `conferences web write`); Wimba #close (1); group activity_stream with items, through dashboard's `render_activity_stream` (2).

**Gate 1** (twin fixtures, DB rows diffed too, `rust/scripts/groups-collab/w12/`): collab 13/13, categories 9/9, invitees 3/3, conferences 11/11, activity_stream 5/5, DB identical in each. Allowed differences: conference `user_ids`/`invitees_ids` are compared as sets (Rails plucks participants without ORDER BY). `X-Canvas-User-Id` is missing on every Rust JSON response, a server-wide gap outside this area; the collaboration handlers set it.
**Gate 2** (`both-modes.sh`, check-suite ids, rust vs external): collaborations ×4 15/15 and 15/15; group_categories_api, manage_new_groups, assignments_submissions_teacher_groups, people: rust 157/157, external 155/157 (people_spec:608 and manage_new_groups_spec:244 fail only Rails-only); collab + groups_student + manage_new_groups: rust 38/38, external 37/38 (manage_new_groups_spec:244); conference, big_blue_button_conference, dashboard, groups_api, stream_items_api, groups_pages_student: 271/271 both modes. One earlier run is void: my gate-1 script had restarted the slot servers without `USE_OPTIMIZED_JS`, so dev bundles failed examples in both modes. Fixed and rerun.
**Gate 3**: POST collaborations/:id 2 rust / 0 proxy; POST courses/:id/groups (invitees) 4/0; POST conferences 12 rust, 3 proxied (calendar_event 1, no time limit 1, close of a no-time-limit conference 1); group categories POST 11 rust, 8 proxied (assign_unassigned).
**Gate 4**: `create_groups` made one group too few → group_categories_api_spec :264, :320, :332 fail; reverted.

**Blockers**: `assign_unassigned_members` (9): Rails shuffles members at random and enqueues a notification job per member. `conference recording_ready` (3): the spec stubs `WebConference.plugins` in-process, so the external server has no BBB plugin and Rails 500s too. BBB index and close (4+): plugin HTTP API. Long-running conferences: `active?` asks the plugin. `groups#show stream items` (4): the stream-item HTML renderer is inline in slot 2's `dashboard_stream_items`. `web_conference create` and `calendar_event update` (8+6) are in `calendar/events_api.rs` (slot 2). `membership create/destroy SubmissionLifecycleManager` (13) is in slot 13's row.
**Not ported (tail, no blocker found)**: group update with `members` (2), `groups#users` group-context pseudonyms (3, needs the shared user serializer), `UserList` invite (3), groups#show upcoming events / concluded course (2+2), conferences#for_user bookmarks (2), and 1-hit unauthorized-HTML and validation-error formats.

| Cost | |
|---|---|
| Wall clock | 15:25Z to 21:40Z |
| Ruby lines (route-groups.md) | 7,567 (4,640 code) |
| Rust lines added | +1,940 / -22 in `rust/crates` (2 commits) |
| Commits | `dafdf4c4d83`, `2869dd88563` |
| Shared-layer changes | none (uses dashboard's `render_activity_stream`, already `pub(crate)`) |
| Slowed by | release builds took 20 to 30 min each under the 6-slot limiter; two builds were killed by memory pressure (exit 144) |
