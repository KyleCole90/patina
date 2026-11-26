# Wave 10 slot 2: layout-dashboard

Timeboxed run, 19:34 UTC to 22:55 UTC on 2026-11-26 (including shared commit-lock queue).

## Targets done
| Target | Commit | Requests moved (cp9) |
|---|---|---|
| Shared `canvas-a11y::sanitize` (`clean_canvas` + `html_text` over `html5ever`, zero new deps) | `b6f1e558991`, `df33a38295b` | Shared infra (unblocks 65 `CanvasSanitize` fallbacks repo-wide; 19 in `CanvasSanitize HTML sanitization`) |
| `complex calendar_event update` + `series event context_code move` + `child_event_data create` | `4defa6db1a3` | 31 (`complex calendar_event update` 19, `series event context_code move` 11, `child_event_data create` 1) |
| `calendar_events form non-course context` + blank `web_conference` + `pages.rs` `Policy::grants` fix | `0cdec538583` | 17 (`form non-course context` 9, `return_to or web_conference` 8) |
| `planner submission feedback_data` + `planner restrict_quantitative_data` + `read_state` unread fix | `15d4d344818` | 16 (`feedback_data` 9, `restrict_quantitative_data` 7; `horizon_course` stays fallback) |
| `observer dashboard` (remove stale fallback, observer planner + K-5 observer prefetch URLs) | `7903c37f442` | 8 (`observer dashboard` 8) |
| `planner_note todo_date cast` (JS `Date#toString()`, `YYYY-MM-DD HH:MM:SS`, 2-digit tz offsets) | `1b31f76cbed` | 6 (`planner_note todo_date cast` 6) |

## Gates
- **Unit/oracle**: `cargo test -p canvas-a11y` 15/15 passed (27/27 Ruby oracle parity cases + all 94 XSS fixtures in `gems/canvas_sanitize/spec/fixtures/xss/*.xss`); `commit-guard.sh` (`table_tests`) passed on all commits.
- **Gate 1**: `cal_update_diff.sh` 16/16 identical & `served="rust"`; `http_diff.sh` `ONLY_CAL=1` 41/41, `RQD=1` 4/4, `CLASSIC=1` 15/15 identical (incl. refused & anon users).
- **Gate 2 (`SLOT=2`, external vs rust)**: `calendar_events_api_spec.rb` 284 examples / 10 failures / 5 pending in both modes (same 10 pre-existing failures); `dashboard_sidebar_spec` (9/9), `dashboard_routing_spec` (9/9), `da_calendar_dashboard_spec` (16/16), `calendar2_with_planner_notes_spec` (15/15), `student_planner_assignments_spec` (10/10), `student_planner_sub_assignments_spec` (6/6) all pass 65/65 in both modes; `calendar2_event_create_spec` (43/0/1 both), `calendar2_general_spec` (external 16/1/1, rust 16/0/1), `calendar2_recurring_events_spec` (external 51/0, rust 50/51 + `:1039` stale-element flake 1/1 pass on rerun).
- **Gate 3**: Observer + planner_notes 617+ `served="rust"` (0 target fallbacks); planner 197 `served="rust"` (0 target fallbacks); calendar Selenium 2,289 `served="rust"` vs 67 `served="proxy"` (56 `user locale, time zone or pronouns`, 0 target fallbacks).
- **Gate 4**: not run due to timebox.

## Left (largest first)
- `CanvasSanitize HTML sanitization` (19) + `api_user_content HTML rewrite` (8) + `activity_stream api_user_content` (13): now unblocked (`canvas_a11y::sanitize` & `canvas_a11y::user_content` are on `HEAD`; call sites in `calendar/{events_api,json,assignments_cal}.rs` and `dashboard/activity.rs`).
- `public calendar iCal/Atom feed` (17): needs ICS/Atom writers, `get_feed_context` UUID/`UserPastLtiId`, overrides, and `shared/unauthorized_feed`.
- `layout feature flag` (`new_user_tutorial`, 17): `borderless_lti` landed; `tutorials_spec.rb` needs a shared `set_tutorial_js_env` helper across ~10 controllers.
- Smaller: `web_conference create` (8), `planner peer_reviews in range` (6), `todo_items ungraded_quizzes` (6), `dashboard_sidebar moderated grading` (6), `calendar broadcast notifications` (5), `appointment group groups without ORDER BY` (5 — kept fallback intentionally, non-deterministic in Rails).

## Notes, Security & Cost
- Shared files: `rust/crates/a11y/src/{sanitize.rs,lib.rs}` (additive, zero new deps).
- Security: `clean_canvas` passes all 94 XSS fixtures and falls back on unknown CSS functions; `events_api.rs` enforces section ownership, destination `:manage_calendar`/`:manage_account_calendar_events`, and AG/section move refusals; `pages.rs` enforces `:manage_calendar` on target user and active non-child non-conference event checks; `planner.rs` falls back on anonymous feedback comments and checks viewer `:manage` for RQD.
- Cost: 19:34–22:55 UTC, 2026-11-26 | Ruby covered: `calendar` 6,755 (4,290) + `dashboard` 3,781 (2,246) + `canvas_sanitize` | Rust added: +1,627 (`canvas-a11y`) + +1,093/-192 (`canvas-web`) | Slowed by shared `commit-paths.sh` lock wait (~40–70 min across 14 workers).
