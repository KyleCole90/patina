# w21 calendar-notify: calendar routes & broadcast notifications

Slot 15. Worktree started from `rust-port` `be5a2440620760740d68594e8191ee5924697518` (Batch 1, Batch 2, Batch 4a+4bcd) and reset cleanly to `2e64355850e` for Batch 3a+3c. Wrapped up early per quota directive (no new ports after Batch 3a+3c).

## Counts

### Calendar routes (`rust/crates/web/src/routes/calendar*`)

- **`Fallback(` sites**: **218 -> 105** (**-113 net / -51.8%**, all landed on `rust-port` via `eec212179a5` + `9ecb86416b7`):

| File | Before (`be5a2440620`) | After (`ba0692b3a39`) | Delta |
|---|---:|---:|---:|
| `rust/crates/web/src/routes/calendar.rs` | 9 | 3 | -6 |
| `rust/crates/web/src/routes/calendar/account_calendars.rs` | 10 | 0 | -10 |
| `rust/crates/web/src/routes/calendar/ag_web.rs` | 8 | 0 | -8 |
| `rust/crates/web/src/routes/calendar/appointment_groups.rs` | 17 | 9 | -8 |
| `rust/crates/web/src/routes/calendar/assignments_cal.rs` | 12 | 9 | -3 |
| `rust/crates/web/src/routes/calendar/events_api.rs` | 64 | 27 | -37 |
| `rust/crates/web/src/routes/calendar/events_web.rs` | 16 | 8 | -8 |
| `rust/crates/web/src/routes/calendar/feed.rs` | 31 | 13 | -18 |
| `rust/crates/web/src/routes/calendar/json.rs` | 10 | 10 | +0 |
| `rust/crates/web/src/routes/calendar/pages.rs` | 39 | 24 | -15 |
| `rust/crates/web/src/routes/calendar/rrule.rs` | 0 | 0 | +0 |
| `rust/crates/web/src/routes/calendar/tz.rs` | 2 | 2 | +0 |
| **Total (`routes/calendar*`)** | **218** | **105** | **-113** |

### Notifications core & repo-wide broadcast notification sites

- **`rust/crates/web/src/notifications.rs` `Fallback(` sites**: **21 -> 4** (**-17 / -81.0%**, landed in `7f26ca046f8`).
- **Batch 3a+3c broadcast notification `Fallback(` sites** (verified and queued in `req.1796961926316524476.2Mdc`): **-17 net** across 10 route files (`pages/api_handlers.rs` 19->14, `quizzes/classic_writes.rs` 13->11, `lti/ags_writes.rs` 22->21, `assignments/unregistered.rs` 33->32, `groups_collab/conf_extra.rs` 17->16, `groups_collab/conf_join.rs` 6->5, `groups_collab/conf_writes.rs` 35->33, `groups_collab/collab_writes.rs` 11->10, `groups_collab/web_extra.rs` 8->7, `groups_collab/groups.rs` 28->26, plus `groups_collab/memberships.rs` broadcast dispatch).
- **Repo-wide `Fallback(` matching `notif|broadcast|mention`** (excluding `ops_w16_notif`, `account_notifications`, `accounts/notifications.rs`, `users/notifications.rs`): **106** (`be5a2440620`) -> **60** (`ba0692b3a39`, landed) -> **43** once `req.1796961926316524476.2Mdc` lands.
- **Total `Fallback(` closed by `calendar-notify`**: **147** (**130 landed on `rust-port`**, **17 queued in `req.1796961926316524476.2Mdc`**).
- **cp20 proxied hits in area**: `cp20-rust` **0 -> 0**, `cp20-proxied` **0 -> 0**.
- **Unregistered Rails routes in area (`rust_registered=no`)**: **0 -> 0**.

## Commits

### Landed on `rust-port`

- **Batch 1** `eec212179a5` — `calendar: port all calendar broadcast notifications`
  - Ported all 15 calendar broadcast notification sites across `events_api.rs`, `events_web.rs`, and `appointment_groups.rs` (`routes/calendar*`: 218 -> 203).
- **Batch 2** `7f26ca046f8` — `notifications: locale assignment emails & HTML/role parity`
  - Cut `notifications.rs` `Fallback(` from 21 to 4: ported `html_to_simple_html` in `canvas-a11y`, localized assignment emails/summaries/dashboard items (course/account/recipient locales), announcement policy checks/created-by-you template/locked-comment note, discussion entry avatars/author email/long-name truncation/anonymous authors/graded subscribers, plus `w21_locale_notif` Gate 1 cases and seed.
- **Batch 4a+4bcd** `9ecb86416b7` — `calendar: port ag_web, ICU, feeds, timetables, and HTML`
  - Closed 98 `Fallback(` sites across 11 files (`routes/calendar*`: 203 -> 105): `account_calendars.rs` (10 -> 0), `ag_web.rs` (8 -> 0), `appointment_groups.rs` (17 -> 9, preserving `updated_at` on sub-context-only updates), `assignments_cal.rs` (12 -> 9), `calendar.rs` (9 -> 3, `.json` POST routes), `events_api.rs` (64 -> 27, duplicate/timetables/assignment-group+recent_activity), `events_web.rs` (16 -> 8, `.json` id stripping), `feed.rs` (31 -> 13, ICU/no-cache headers), `pages.rs` (39 -> 24, `Page.env` 404 context), `json.rs`, `error_pages.rs`.

### Verified & queued in `commit-queue`

- **Batch 3a+3c** `req.1796961926316524476.2Mdc` (`COMMIT_BASE=2e64355850e`, 0 drift vs `ba0692b3a39`) — `notifications: port wiki, quiz, AGS, conf, collab, group`
  - 15 files (`db/src/{lib,notify_w21_rows}.rs`, `web/src/{lib,notifications_w21}.rs`, `pages/api_handlers.rs`, `quizzes/classic_writes.rs`, `lti/ags_writes.rs`, `assignments/unregistered.rs`, `groups_collab/{conf_extra,conf_join,conf_writes,collab_writes,web_extra,groups,memberships}.rs`).
  - Closes 17 broadcast notification `Fallback(` sites: `Updated Wiki Page` (course/group/concluded/locked/module/selective-release), classic quiz `notify_of_update` (with `!muted` guard) and `due_at` change, AGS line item `Assignment Created` (with `test_mode` `localhost` host), dead assignment duplicate guard removal, `Web Conference Recording Ready`, `Web Conference Invitation` (join + calendar sync), `Collaboration Invitation`, and `GroupMembership` broadcasts (create, invite, memberships).

## Verification (Gates 1, 2, 4, write-safety)

- **Write-safety**: `python3 rust/scripts/write-safety/check.py` -> `0 fallback(s) after a write` on all batches (all 15 Batch 3a+3c files clean).
- **Batch 1 (`eec212179a5`)**:
  - Gate 1: `w21_cal` **33/33**, `ag` **14/14**, `feed` **22/22** identical, all `[rust]`.
  - Gate 2: 6 calendar/AG specs (**446 examples, 0 Rust-only failures**).
  - Gate 4: mutant on `plan_new_event_for_ctx` dropped `w21_cal` `33/33 -> 26/33`.
- **Batch 2 (`7f26ca046f8`)**:
  - Gate 1: `w21_locale_notif` all identical `[rust]`; verified `notifications.rs` `21 -> 4` on `rust-port`.
  - Gate 2 & Gate 4 passed prior to landing.
- **Batch 4a+4bcd (`9ecb86416b7`)**:
  - Gate 1: `w21_cal_4a` **23/23** + `w21_cal_4bcd` **38/38** + `feed` **22/22** + `ag` **14/14** = **97/97 identical, 100% `[rust]`**, zero DB diffs.
  - Gate 2 (5 specs, **418 examples, 0 Rust-only failures**):
    - `appointment_groups_api_spec.rb`: 48/0/1p (ext 48/0/1p)
    - `calendar_events_api_spec.rb`: 284/7/5p (ext 284/10/5p)
    - `account_admin_calendar_settings_spec.rb`: 20/0 (ext 20/0)
    - `calendar_events_controller_spec.rb`: 34/14 (ext 34/14)
    - `calendars_controller_spec.rb`: 32/18/2p (ext 32/18/2p)
  - Gate 4: mutant `b4a-gate4.patch` dropped `w21_cal_4a` `23/23 -> 21/23`.
- **Batch 3a+3c (`req.1796961926316524476.2Mdc`)**:
  - Gate 1 (`w21_3ac`): **0 notification (`messages`/`delayed_jobs`/`stream_items`) diffs** across all 7 wiki page `notify_of_update` cases (6/7 byte-identical DB+HTTP; locked-module differs only on Rails lazy `context_module_progressions` creation), both classic quiz update cases, AGS line item create, `group create with invitees` (random `groups.uuid` only), and `group membership add accepted` (identical). Note: `dev` unoptimized musl binary hits a thread-stack overflow on the HTML 401 layout in `web conference join new participant` (`opt-level=1` gate binary passes it).
  - Gate 2 (4 specs, **224 examples, 0 notification regressions**):
    - `wiki_pages_api_spec.rb`: 57/2 (ext 57/2, exact same 2 failing examples)
    - `conferences_api_spec.rb`: 25/3/6p (ext 25/3/6p, exact same 3 failing examples)
    - `collaborations_api_spec.rb`: 18/0 (ext 18/0)
    - `groups_api_spec.rb`: 124/6/1p (ext 124/5/1p; the 1 diff is non-deterministic `users` array ordering on line 528, same flake noted in `w21-groups.md`).
  - Gate 4: mutant `b3ac-gate4.patch` (`"Updated Wiki Page"` -> `"Updated Wiki PageX"`) broke all 5 active wiki notification cases (`normal`, `group page`, `locked page`, `module page`, `selective release`) from identical to `rows differ`.

## What Is Left (with Owners)

### Calendar routes (`105` remaining `Fallback(` sites — owner: `calendar-notify`)

- `events_api.rs` (27): appointment slot create, attachment associations, `web_conference` create/update, assignment `due_at` via calendar, series/rrule edge cases, timetable explicit dates.
- `pages.rs` (24): multi-shard contexts, `web_conference` plugin/form, `return_to` redirect edge cases, edit/show complex states.
- `feed.rs` (13): non-ics/atom formats, multi-context feeds, combining-marks line folding, Atom sub-assignment/control chars.
- `json.rs` (10): `api_user_content` HTML rewrite, missing preloaded facts.
- `assignments_cal.rs` (9): `api_user_content`, observer overrides, sub-assignments.
- `appointment_groups.rs` (9): non-course contexts, invalid `sub_context` ids, `normalize_recipients`.
- `events_web.rs` (8): HTML validation error re-renders, complex/children update and destroy.
- `calendar.rs` (3): non-numeric id, multi-shard, `collate_by` shared helper.
- `tz.rs` (2): invalid/unknown timezone strings.

### Notifications core (`4` remaining `Fallback(` sites — owner: `calendar-notify`)

- `notifications.rs:686` (`notification: section-specific announcement` — planner logic ready to wire into announcements/discussions).
- `notifications.rs:760` (`notification: html_to_simple_html` error fallback).
- `notifications.rs:350`, `notifications.rs:1663` (internal `Err(why)` wrappers).

### Remaining repo-wide broadcast notification `Fallback(` sites (`41` outside `notifications.rs` after Batch 3a+3c)

- **Discussions & GraphQL mentions / section announcements** (14 sites — owners: `discussions`, `graphql-b`, `calendar-notify`): `discussions/topics.rs` (5), `discussions/entry_create.rs` (3), `discussions/entries.rs` (1), `discussions/topic_stream.rs` (1), `graphql/ops_wave10.rs` (3), `graphql/ops_wave7.rs` (1).
- **Assignments overrides / checkpoints / LOD & LTI grade passback** (10 sites — owners: `assignments`, `lti-reg`, `calendar-notify`): `assignments/overrides.rs` (4), `assignments/api_crud.rs` (2), `assignments/date_details.rs` (1), `assignments/checkpoints.rs` (1), `assignments/checkpoint_dates.rs` (1), `lti/grade_passback.rs` (1).
- **Enrollments, courses, account admins, group categories, misc** (10 sites — owners: `enrollments`, `courses`, `accounts-shell`, `groups`, `rubrics-misc`, `calendar-notify`): `accounts/admins.rs` (2), `groups_collab/categories.rs` (2 — `assign_unassigned_members` sync/bulk notifications), `misc.rs` (2), `enrollments/api.rs` (1), `courses/writes.rs` (1), `courses/extra_actions.rs` (1), plus `submissions/updates.rs` comment/grade notifications.
- **Auth, users & registration transactional emails** (7 sites — owners: `users`, `auth`): `users/create.rs` (2), `registration.rs` (2), `auth/communication_channels.rs` (2), `users/w16_routes.rs` (1), `auth/otp.rs` (1).
