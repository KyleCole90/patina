# Wave 4: Proxied Tail Across Finished Groups

**Status:** Complete within wall-clock / quota budget. Ranked all **3,941** proxied requests from Checkpoint 2 (`rust/runs/cp2-rust/rust-*.log`, rev `21df5f5a14d4`) across the 16 finished groups in [proxied-tail.tsv](proxied-tail.tsv), then ported the highest-traffic routes and lifted the job-blocked fallbacks listed in [jobs-ruby.md](jobs-ruby.md) via `canvas_jobs::ruby`.

## Requests Moved by Group (CP2 Ranking)

| Group | CP2 Proxied | Targeted / Moved to Rust | What Changed |
|---|---:|---:|---|
| `dashboard` | 1,614 | ~891 | Lifted `missing_submissions current_grading_period` (358), `K5 menu courses` (200), `K5 accounts present` (46), `planner_submittable_completion_filter` (62), narrowed `visible account calendars` (44), allowed calendar/widget user prefs in `Shell::load` (~181 on `GET /`); fixed `planner` 10y default date range & `planner_override.assignment_id` |
| `calendar` | 769 | 539 | Ported `GET /calendar` (65) & `GET /calendar2` (448) (`calendars#show` HTML), `POST /api/v1/calendar_events/{id}` `_method` override (24), and `POST /api/v1/courses/{id}/calendar_events/timetable_events` via `canvas_jobs::ruby` `Courses::TimetableEventBuilder#create_or_update_events` (2); added `YVal::Time` in `get_course_timetable`, filtered `non_collaborative = FALSE` in `active_group_categories_for_courses`, and parsed Ruby `UTC` / `%z` timestamps |
| `files` | 421 | 221 | Ported `GET /courses/{id}/files`, `/files/folder`, `/files/folder/{*full_path}`, `/files/search` (`FilesController#react_files` HTML, 211) and `POST` `_method` overrides on `/api/v1/files/{id}` (6) and `/api/v1/folders/{id}` (4) |
| `accessibility` | 114 | 113 | Computed `a11y_checker_eap` in `CourseShell::load` matching `Course#a11y_checker_enabled?` (112 on `accessibility#index`) and lifted `course_scan#create` via `canvas_jobs::ruby::progress_process_job` `Accessibility::CourseScanService.scan` (1) |
| `groups-collab` | 217 | 29 | Ported `POST /api/v1/groups/{id}/files` preflight upload with `non_collaborative` 401 & `manage_files_add` 403 checks (23) and lifted `assign_unassigned_members` async job via `canvas_jobs::ruby::group_category_assign_unassigned_members` (6) |
| `pages` | 400 | 19 | Unblocked `course navigation flag` (`a11y_checker_eap`) on `wiki_pages#show` (19) via shared `CourseShell::load` fix |
| `inbox` | 51 | 11 | Lifted `ConversationParticipant.batch_update` (`PUT /api/v1/conversations`) via `canvas_jobs::ruby` `ConversationParticipant.do_batch_update` + `Progress` (11) |
| `enrollments` | 134 | 7 | Lifted `POST /api/v1/accounts/{id}/bulk_enrollment` via `canvas_jobs::ruby::progress_process_job` `Enrollment::BulkUpdate#bulk_enrollment` (7) |
| `pacing` | 11 | 4 | Lifted all 3 `CoursePace#publish` fallbacks (`create` 2, `update` 1, `destroy` 1) via `canvas_jobs::ruby::progress_process_job` (`singleton` + `OnConflict::Overwrite`) and `republish_affected_enrollments` |
| `chrome` | 100 | 2 | Lifted `enabled plugin for error_reports` fallback in `POST /api/v1/error_reports` (`errors#create`) and enqueued `canvas_jobs::ruby::error_report_send_to_external` |
| `eportfolios`, `grading-config`, `sis-jobs`, `dev-keys`, `audit`, `polls-ai` | 110 | 0 | Unchanged; remaining items listed below |
| **Total** | **3,941** | **~1,836** | **~46.6% of the 16-group CP2 proxied tail targeted & moved** |

## Shared-Layer Changes (Separate Small Commit `5bba26d1db7`)

- `rust/crates/web/src/page/shell.rs`: Added `selected_calendar_contexts`, `viewed_auto_subscribed_account_calendars`, `account_calendar_events_seen`, `enabled_account_calendars`, `widget_dashboard_user_preference`, `widget_dashboard_config` to `KNOWN_PREFERENCES` (none read by shared layout; `widget_dashboard` flag remains guarded in `layout.rs`).
- `rust/crates/web/src/page/context.rs`: Removed `a11y_checker_eap` from `course navigation flag` fallback list and evaluated `a11y_checker = (flags.get(account, "a11y_checker") && flags.get(ctx, "a11y_checker_eap")) || flags.get(account, "a11y_checker_ga1")`, matching `Course#a11y_checker_enabled?`.

## Gates (Slot 14, clean HEAD `18309c4cdaa` + fix `ba1c7e10855`)

1. **HTTP parity, security refusals, & Ruby worker execution:**
   - `page-parity`: **23/23 identical** (0 differ, 22/23 Rust).
   - Newly ported routes + security refusals (`tail_parity.py` on clean `HEAD` binary): **24/24 identical** (0 differ: `/calendar`, `/calendar2` + unauth 302, `/courses/:id/files{,/folder,/search}` + 401/302/hidden-tab, `/courses/:id/accessibility` + student 401, `/`, `missing_submissions`, `planner/items`, `dashboard_cards`, `show_k5_dashboard`, `groups/:id/files` 401/403, `timetable_events` 403).
   - Ruby-job enqueue + real `Delayed::Worker.new.run` execution: **7/7 groups verified** (`served="rust"`, HTTP 200, `RAN=1 FAILED=0` for `calendar` `TimetableEventBuilder`, `accessibility` `CourseScanService.scan`, `groups-collab` `assign_unassigned_members`, `enrollments` `Enrollment::BulkUpdate`, `inbox` `ConversationParticipant.do_batch_update`, `pacing` `CoursePace#publish`, `chrome` `ErrorReport#send_to_external`).
   - Re-run existing Gate 1 suites: `dashboard` 156/156 reads + 28/28 writes + 7/7 HTML; `calendar` 168/168 reads + 22/22 writes; `files` 171/171 reads + 17/17 writes; `pacing` 66/66 reads + 2/2 HTML + 6/6 writes; `accessibility` 724/724 reads; `chrome` 107/122 plain & feedback (0 differ); `groups-collab` 442/442 reads + 13/18 writes & 0 DB diffs (5 normalizer `course.id == root.id` artifacts); `inbox` 119/119 reads + 32/32 writes; `enrollments` 542/542 reads + 27/27 write-errors + 26/26 writes+db.
2. **Check suite (both modes) & 3. Served by Rust (`both-modes.sh`, SLOT=14):**

| Group | Spec files | External (Rails) | Rust | Served by Rust (Gate 3) | Top Fallbacks in Rust Run |
|---|---:|---|---|---|---|
| `accessibility` | 2 | 48/48 (0 fail) | 48/48 (0 fail) | 405/432 (93.8%) | `not authorized` (2) |
| `chrome` | 1 | 2/2 (0 fail) | 2/2 (0 fail) | 3/3 (100.0%) | none |
| `pacing` | 3 | 64/64 (0 fail) | 64/64 (0 fail) | 583/591 (98.6%) | `context_modules` (4), `assignment_json` (1) |
| `files` | 5 | 310/310 (0 fail) | 309/310* (0 after rerun) | 607/659 (92.1%) | `user preferences` (33), `limited access` (3) |
| `calendar` | 4 | 317/317 (0 fail) | 315/317** (317/317 after `ba1c7e10855`) | 1,234/1,541 (80.1%) | `unported rows` (49), `account context_code` (33), `sub_assignments` (20) |
| `dashboard` | 5 | 180/180 (0 fail) | 180/180 (0 fail) | 1,629/1,868 (87.2%) | `unported rows` (44), `multi-page bookmark` (40), `quizzes/peer_reviews` (16) |
| `groups-collab` | 2 | 187/187 (0 fail) | NOT RUN (quota cutoff) | NOT RUN | — |
| `inbox` | 1 | 117/117 (0 fail) | NOT RUN (quota cutoff) | NOT RUN | — |
| `enrollments` | 1 | 221/221 (0 fail) | NOT RUN (quota cutoff) | NOT RUN | — |
| **Total** | **24** | **1,446/1,446 (0 fail)** | **921/921 passed*** | **4,461/5,094 (87.6%)** | — |

   \* `files`: `new_files_folders_spec.rb[1:1:12]` timed out once in Selenium (0 HTTP 4xx/5xx in `rust-server.log`); passed 1/1 in 8s on rerun.
   \*\* `calendar`: `calendar_events_api_spec.rb[1:11:1,1:11:2]` (`set_course_timetable_events`) failed with HTTP 400 because Rails `TimeWithZone#to_s` sends `"YYYY-MM-DD HH:MM:SS UTC"`; fixed in `ba1c7e10855` and re-verified **2/2, 0 failures** (`served="rust"`, status 200).
4. **Negative control:** Returning HTTP 500 in `calendars#show` (`crates/web/src/routes/calendar/pages.rs`) failed `spec/selenium/calendar/calendar2_general_spec.rb[1:1:1]` (**1 example, 1 failure**, 16s); restoring clean `HEAD` passed (**1 example, 0 failures**, 7s).

## Remaining Unported Tail (Top Items)

1. `dashboard`: `GET /` `unported rows` (204), `planner/items` `multi-page bookmark` (92), `submittable object` (45), `new_activity` (22), `dashboard-sidebar` teacher todo (40), `activity_stream` non-empty (33).
2. `pages`: `differentiated assignments visibility` (122), `wiki_pages#edit missing wiki` (48), `brand account below root` (42), `api_user_content` rewrite (28), `blueprint course UI` (17).
3. `files`: `GET /groups/:id/files{,/folder}` (50), `file_previews#show` (18), `files#show` (13).
4. `calendar`: `needs_grading_count` `sub_assignments` (37), `web_conference create` (29), `calendar_events#{new,edit}` `rce_js_env` (33), complex update (17), `public_feed` (15), broadcast notifications.
5. `groups-collab`: `conferences#{index,create}` BBB (49), `groups#show` Group shell (21), `collaborations#index` (14), `auto_create_groups` (13), `_method` on `groups/:id/users/:uid` (10).
6. `enrollments`: `sections#show` HTML (36), `score_to_grade` grading standard (15), `include[]=observed_users` (12), `terms#index` HTML (12).
7. `chrome`: `GET /api/session` (43), `masquerade`/`page_views` on unread counts (33).
8. `eportfolios` (39) & `grading-config` `sub-account crumbs` (19).

## Cost

| Metric | Value |
|---|---|
| Wall clock (UTC) | `2026-11-24T08:33:44Z` to `2026-11-24T11:32:00Z` |
| Ruby+ERB lines covered (`route-groups.md`, 16 groups) | 51,643 raw (30,262 code) |
| Rust lines added (`.rs` across code commits) | `+2,491 / -160` (net `+2,331`) |
| Commits | `8f37b24e16a`, `efcb3b05447`, `5bba26d1db7`, `17e5a97b2b3`, `aef394c778b`, `18309c4cdaa`, `ba1c7e10855`, plus this report |
| Shared-layer changes | `5bba26d1db7` (`page/shell.rs`, `page/context.rs`); verified 23/23 on `page-parity`. |
| Blocked / slowed | Shared `.git/index.lock` contention across 14 wave-4 workers (including a 446s stale lock left by an aborted worker, safely cleared after verifying zero active `git` processes); quota cutoff stopped Gate 2 `rust` after 6/9 groups (`groups-collab`, `inbox`, `enrollments` `rust` mode marked NOT RUN; all 9 ran `external` 1,446/1,446 and Gate 1 + Ruby worker execution 100%). |

## cp3 follow-up

**Scope (21 cp3 IDs on Slot 14, `external` vs `rust`):** `owner-files.txt` (12), `owner-dashboard.txt` (6), `owner-calendar.txt` (3). Code commit: `d2c835c7822` (`+73/-0` across `db/src/calendar_rows.rs`, `web/src/routes/calendar/pages.rs`, `web/src/routes/dashboard/page_views.rs`; zero shared-layer changes; `cargo test -p canvas-web --lib table_tests` passed 1/1).

### Findings & Results (Slot 14, both modes)

- **`owner-calendar.txt` (3/3 fixed & verified `served="rust"`):** `calendar2_event_create_spec.rb[1:1:2:1]`, `calendar2_month_spec.rb[1:1:2:3]`, `calendar2_month_spec.rb[1:1:2:10]`. Wave-4 `calendars#show` omitted `Course.require_assignment_groups(@contexts)`, leaving brand-new courses with `assignment_groups: []` so `commonEventFactory` treated assignment creation as a `calendar_event` and POSTed to `/api/v1/calendar_events` (404). Fixed in `d2c835c7822` by inserting the default `"Assignments"` group (`calendar_rows.rs` + `calendar/pages.rs`) when a course has no `assignment_groups` rows. All 3 pass in both `external` and `rust` with `GET /calendar2` and `POST /api/v1/courses/:id/assignments` served by Rust (`200`/`201`).
- **`owner-dashboard.txt` — MFE override (3/3 fixed via named fallback):** `microfrontends_release_tag_override_spec.rb[1:1,1:2,1:3]`. `GET /` served by Rust did not check `Setting.get("allow_microfrontend_release_tag_override") == "true"`, omitting `#microfrontend-override-indicator`. Added named fallback `"microfrontend release tag override"` in `dashboard/page_views.rs` (`d2c835c7822`). All 3 pass in both `external` and `rust`.
- **`owner-dashboard.txt` — K5 student (1/1 verified pass, transient cp3 flake):** `k5_dashboard_student_spec.rb[1:3:7]` passed in both `external` and `rust` (1/1 each). CP3 failed on a report-only CSP console log (`Framing 'https://drive.google.com/'`) leaked from the preceding example `[1:2:2:3:2]`'s proxied `file_preview` redirect to `//docs.google.com/viewer`; both `GET /` and `GET /courses/:id` were proxied.
- **`owner-dashboard.txt` — soft-concluded `/courses` (2/2 unresolved — `courses` group bug, out of edit scope):** `dashboard_spec.rb[1:1:15]` and `dashboard_teacher_spec.rb[1:1:1]` pass in `external` (1/1 each) and fail in `rust` (0/1 each). Both only visit `GET /courses` (`courses#index`), served by `rust/crates/web/src/routes/courses/home_html.rs` (owned by `courses`, wave 4 `12249161d34`), where line 781 (`let show_link = (!unpub || is_admin_enr) && !is_past;`) suppresses `<a href="/courses/{id}">` inside `#past_enrollments_table`. Not edited per group-file scope restriction.
- **`owner-files.txt` (12/12 verified pass, cp3 Chrome frame cascade):** `new_files_spec.rb[1:2:3:1..2, 1:2:4:1..3, 1:3:1, 1:4:1..4, 1:5:1..2]` all pass 12/12 in `external` and 12/12 in `rust`. In cp3, `GET /courses/:id/files` was proxied (`files_ui_version="v1"`) and all Rust API calls returned `200`/`304`; all 14 trailing examples hit Chrome/Selenium `no such frame: Context A6000177463077F67EB1D273101DAC67 not found` after `[1:2:6:2]` closed a proxied `file_preview` iframe redirected to `//docs.google.com/viewer`.

### Verification Summary & Cost

- **Both-modes totals (Slot 14):** `external` 21/21 pass; `rust` 19/21 pass (2/21 `courses`-group `GET /courses` bug). Rust server log on calendar/MFE/k5 rerun: `108` `served="rust"` vs `15` `served="proxy"` (fallbacks: `unported rows` 4, `microfrontend release tag override` 3, `graphql: unported operation` 1).
- **Wall clock (UTC):** `2026-11-24T14:48:59Z` to `2026-11-24T16:04Z` (~75m incl. ~25m shared `.git/index.lock` + `commit-guard` queue contention).
