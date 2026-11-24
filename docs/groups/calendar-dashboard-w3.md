# Wave 3: `calendar` + `dashboard`

**Ported (fallbacks removed):**
- **`calendar`**: `assignment_json` & `sub_assignment` events (`GET /api/v1/calendar_events?type=assignment|sub_assignment`, `GET /api/v1/calendar_events/assignment_:id`); pure-Rust TZif v1-v3 timezone engine (`/usr/share/zoneinfo`, `time_zone_edited`, non-UTC user/account TZ); RRULE recurring series `create`/`update` (`which=one|all|following`, single↔series)/`destroy`; `group_json` for participants & `appointment_groups/:id/groups`; multi-context AG `common_ag_context_codes`.
- **`dashboard`**: `users#todo_items`, `users#todo_item_count`, `users#upcoming_events`; non-empty `users#missing_submissions` (with `include[]=planner_overrides` & `include[]=course`); `planner#index` non-note items (`Assignment`, `CalendarEvent`, `WikiPage`, `DiscussionTopic`, `Announcement`, `all_ungraded_todo_items`, `ungraded_todo_items`, `incomplete_items`, `complete_items`); non-UTC planner TZ; course image attachments (`image_id`).
- **Security fix (`774f43b5b87`)**: moved `observed_user_id` `context_codes` narrowing in `dashboard/planner.rs` into `set_user` ahead of all filter paths (including `filter=all_ungraded_todo_items`), matching `PlannerController#set_user` (`app/controllers/planner_controller.rb:186-199`) and returning 401 when no observed course codes remain; covered by 7 parity cases (non-observer student/teacher refusals + real observer cases).
- **Remaining named fallbacks**: `calendar` — `calendars#show` HTML, `calendar_events#{new,edit,show}` RCE/ERB HTML, `public_feed` iCal/Atom, `TimetableEventBuilder`, `needs_grading_count` on sub-assignments, broadcast notifications, `web_conference`, `CanvasSanitize`/`api_user_content`, observer assignment overrides, `calendar_events_api_pagination_enhancements`; `dashboard` — `missing_submissions` `current_grading_period`, planner quizzes/peer-reviews/sub-assignments/`new_activity`/submittable objects, teacher/observer `dashboard-sidebar` partials, non-empty `activity_stream` / `dashboard_stream_items`, K5/widget/educator/observer dashboards, `page_views_enabled`.

## Gates (clean HEAD `5f0b3d9f5fb`, `SLOT=6`, `cargo check --workspace` + `table_tests` 1/1 + `routes::calendar` 3/3 pass)

1. **HTTP parity**:
   - `calendar` (`rust/scripts/calendar/http_diff.sh`): **168/168 reads** identical (0 diffs), **22/22 writes** identical (0 diffs), **322/322 (100.0%)** served by Rust.
   - `dashboard` (`rust/scripts/dashboard/http_diff.sh`): **156/156 reads** identical (0 diffs, incl. all 7 `observed_user_id` refusal/observer cases), **28/28 writes** identical (0 diffs), **7/7 HTML** identical (0 diffs), **284/309 (91.9%)** served by Rust (25 named fallbacks).
2. **Check suite (`external` vs `rust`, 1 spec process at a time)**:
   - `calendar` (14 files, **518 examples**): `calendar_events_api` 269/269 (295s) & 269/269 (276s); `appointment_groups_api` 47/47 (74s) & 47/47 (37s); `calendar2_recurring_events` 51/51 (210s) & 51/51 (116s); `calendar2_month` 48/48 (210s) & 48/48 (152s); `account_admin_calendar_settings` 20/20 (38s) & 20/20 (33s); `calendar2_general` 15/15 (54s) & 15/15 (36s); `calendar2_other_calendars` 19/19 (67s) & 19/19 (54s); `calendar2_sidebar` 14/14 (48s) & 14/14 (35s); `calendar2_new_scheduler` 9/9 (40s) & 9/9 (30s); `calendar2_new_scheduler_teacher` 9/9 (40s) & 9/9 (30s); `calendar2_student` 8/8 (27s) & 8/8 (30s); `calendar2_scheduler_student` 6/6 (27s) & 6/6 (22s); `calendar2_24hour_time` 2/2 (9s) & 2/2 (9s); `calendar2_scheduler_teacher` 1/1 (8s) & 1/1 (6s on rerun; initial run hit Ruby 3.4 `StaleElementProtection` `URI::InvalidURIError`). **518/518 pass in both modes, 0 Rust-only failures.**
   - `dashboard` (18 files, **318 examples**): `todo_items_api` 44/44 & 44/44; `upcoming_events_api` 6/6 & 6/6; `course_nicknames_api` 18/18 & 18/18; `favorites_api` 15/15 & 15/15; `history_api` 13/13 & 13/13; `stream_items_api` 35/35 & 35/35; `student_planner_assignments` 10/10 & 10/10; `student_planner_sub_assignments` 6/6 & 6/6; `dashboard_todo` 9/9 & 9/9; `dashboard_coming_up` 7/7 & 7/7; `dashboard_sidebar` 9/9 & 9/9; `dashboard_teacher` 16/16 & 16/16; `dashcards` 22/22 & 21/22 (`dashcards_spec.rb:299` passed 1/1 in 6s on rerun; Enter-key React race on fast Rust `PUT`); `dashboard` 36/36 & 36/36; `teacher_planner` 2/2 & 2/2; `calendar2_with_planner_notes` 15/15 & 15/15; `student_planner` 45/45 & 45/45; `recent_activity/dashboard` 10/10 & 9/10 (`[1:3:1]` fails in `discussions` — see CP2 below). **318/318 external, 317/318 dashboard-owned rust (0 dashboard Rust-only failures).**
   - **Checkpoint 2 (20 IDs in `owner-calendar-dashboard-w3.txt`)**: **19/20 PASS** in both modes, **1/20** owned by `discussions`:
     - `calendar_events_api_spec.rb[1:1:30:3:1]` — PASS (fixed `ce45f19cd58`: AG child user `context_id` fallback).
     - `calendar_events_api_spec.rb[1:2:3]` — PASS (fixed `ce45f19cd58`: null `description` when `locked_for_user`).
     - `calendar_events_api_spec.rb[1:2:17:4:1:1]` — PASS (fixed `ce45f19cd58`: observer override fallback).
     - `todo_items_api_spec.rb[1:24:1]` — PASS (fixed `ce45f19cd58`: quiz overrides in `ungraded_quizzes_needing_submitting_count`).
     - `upcoming_events_api_spec.rb[1:2:3:3]` — PASS (fixed `ce45f19cd58`: hide unpublished courses from students).
     - `calendar2_month_spec.rb[1:1:2:4:8]`, `[1:1:2:4:9]`, `[1:1:2:8]`, `[1:1:2:9]` — all 4 PASS (fixed `ce45f19cd58`: course-level `peer_review_allocation_and_grading` flag).
     - `k5_dashboard_student_spec.rb[1:2:2:2:1]` — PASS in both modes (8s external, 7s rust).
     - `student_planner_sub_assignments_spec.rb[1:1:1]`..`[1:1:6]` — all 6 PASS (fixed `ce45f19cd58`: `has_sub_assignments` fallback in `planner.rs`).
     - `recent_activity/dashboard_spec.rb[1:1:2]`, `[1:2:2]` — both PASS (fixed `ce45f19cd58`: section-specific announcement filtering in `planner_discussions`).
     - `recent_activity/dashboard_spec.rb[1:3:1]` — FAILS in `rust` only, **not calendar/dashboard** (zero calendar/dashboard routes served; hits `discussions` `DELETE /api/v1/courses/:id/discussion_topics/:id` which leaves `stream_item_instances` stale before Rails' `GET /courses/:id`).
     - `dashboard_observer_spec.rb[1:6:2]` — PASS in both modes (11s external, 10s rust).
3. **Served by Rust (Gate 2 logs)**:
   - `calendar`: **1,823 of 2,301 (79.2%)** overall (**91.5%** of API requests; up from 67.5% in wave 2). Top fallbacks: `calendars#show HTML page` 295, `needs_grading_count for assignment with sub_assignments` 35, `(unrouted/unknown)` 17, `calendar broadcast notifications` 16, `public calendar iCal/Atom feed` 15, `web_conference create` 15, `calendar_events#new rce_js_env HTML` 12, `CanvasSanitize HTML sanitization` 11, `observer assignment overrides in calendar` 10.
   - `dashboard`: **1,046 of 1,375 (76.1%)** across all 18 files (`planner/items` 367/470 = 78.1%, `dashboard_cards` 185/186 = 99.5%, `GET /` 144/169 = 85.2%, `todo` 28/39 = 71.8%, `todo_item_count` 4/4 = 100%, `upcoming_events` 5/6 = 83.3%). Top fallbacks: `missing_submissions current_grading_period` 61, `planner quizzes, peer_reviews, or sub_assignments in range` 48, `dashboard_sidebar teacher todo/coming up items` 36, `activity_stream non-empty stream_item_json` 34, `planner new_activity items` 18, `planner assignment with submittable object` 16.
4. **Negative control**: forcing `render_assignment_events_for_user` to return `[]` failed `calendar_events_api_spec.rb[1:2:1]` (1/1 fail) and forcing `todo_items_action` to return `[]` failed `todo_items_api_spec.rb[1:1]` (1/1 fail); restoring clean `5f0b3d9f5fb` passed both (0 failures, 6s each).

## Cost
| | |
|---|---|
| Wall clock (UTC) | `2026-11-23T22:38:00Z` to `2026-11-24T03:38:00Z` |
| Ruby lines covered | 10,536 (6,536 code): `calendar` 6,755 (4,290) + `dashboard` 3,781 (2,246) |
| Rust added (wave 3) | +7,068 / -489 (net +6,579) in `rust/crates/`; +263 / -2 in `rust/scripts/` |
| Commits | `774f43b5b87`, `69e45eb6735`, `e12c32330f4`, `ce45f19cd58`, `7bf45e8a812`, `5f0b3d9f5fb`, and this report |
| Shared-layer changes | None |

**Blocked / slowed:** concurrent wave-3 builds temporarily broke shared-checkout compilation (`files_store.rs`, `courses/{misc,tabs}.rs`) before `b028dc14c5e`; heavy concurrent `rustc` contention slowed release musl builds; Gate 2 caught two real bugs after `ce45f19cd58` (`discussion_checkpoints` has `applies_to: Account` not `Course` → fixed `7bf45e8a812`; `GroupCategory#groups` has no `ORDER BY` → fixed `5f0b3d9f5fb`).
