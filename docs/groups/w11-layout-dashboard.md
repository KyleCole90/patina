# Wave 11 slot 2: layout-dashboard

Timeboxed run, 08:53 UTC to 11:17 UTC on 2026-11-27.

## Targets done
| Target | Commit | Requests moved (cp10) |
|---|---|---|
| `page views` (DB inserts in `api/mod.rs` & `layout.rs`, HS256 `page_view_jwt`, `ENV.page_view_update_url`, `#global_nav_history_link`, `#page_view_id`) | `09d11513420` | 67 (`page views` 67) |
| `layout feature flag` (`new_user_tutorial`: `full-width` body class, `new_user_tutorials` CSS, toggle/tray mounts; fix `/courses/:id/files` `ctx.can("manage")`) | `ad24ac1d70c` | 17 (`layout feature flag` 17) |
| Shared `a11y/db`: backwards-compatible `prepare/finish_api_user_content_with_media` (`a.instructure_inline_media_comment` -> `<video>`/`<audio>`) + `any_media_tracks_for_media_ids` | `6f4df660b03` | Shared infra (unblocks media comments in `api_user_content`) |
| `CanvasSanitize` + `api_user_content` in `html_message`, `calendar_events` (create/update/show/index/assignments), and `activity_stream` | `e0e582f4fe1` | 65 (`html_message needs CanvasSanitize` 33, `activity_stream api_user_content` 13, `CanvasSanitize HTML sanitization` 11, `api_user_content HTML rewrite` 8) |

## Gates
- **Unit**: `cargo test -p canvas-web --lib page::layout::tests` 4/4, `table_tests` 1/1; `cargo test -p canvas-a11y` 15/15 + 2/2; `commit-guard.sh` passed on all 4 commits.
- **Gate 1 (`SLOT=2`)**: `page_views_diff.py` 13/13 same (12/13 rust, pv4 fallback + Rails `PageViewJwt.decode` verified); `tutorial_diff.py` 16/16 same (15/16 rust, 1 refused); `sanitize_diff.py` 14/14 same (11/14 rust, incl. refused, anon, and `locked: true` attachment refusal).
- **Gate 2 (`SLOT=2`, external vs rust)**: `history_api_spec` (13/13), `navigation_spec` (11/11), `new_navigation_spec` (10/10), `users_spec` (15/15), `tutorials_spec` (15/15), `notifications_spec` (10/10), `stream_items_api_spec` (35/35), `calendar2_new_scheduler_teacher_spec` (9/9), and `calendar_events_api_spec` HTML/sanitize/media/location examples (7/7) — **125/125 passing in both modes**.
- **Gate 3**: page views `served="rust": 358` (0 target fallbacks); tutorials `served="rust": 113` (0 target fallbacks); sanitize/user_content `served="rust": 279` (0 target fallbacks).
- **Gate 4 (negative control)**: breaking `rewrite_api_user_content` caused `stream_items_api_spec.rb:358` to fail (`1 example, 1 failure`); reverting restored pass (`1 example, 0 failures`).

## Left (largest first)
- `public calendar iCal/Atom feed` (17): Gate 1 script `feed_diff.py` + live Rails parity notes archived in `/scratch/wave11-leftovers/layout-dashboard/target4-public-feed/`.
- Smaller tail: `web_conference` create/update/serializer (17), `dashboard_sidebar moderated grading` (6), `todo_items ungraded_quizzes quiz_json` (6), `planner peer_reviews in range` (6), `calendar broadcast notifications` (5). `appointment group groups without ORDER BY` (5) stays fallback intentionally.

## Notes, Security & Cost
- Shared files: `rust/crates/a11y/src/user_content.rs`, `rust/crates/db/src/calendar_rows.rs`, `rust/crates/web/src/api/mod.rs`, `rust/crates/web/src/page/{env,env_helpers,layout,mod}.rs`, `rust/crates/web/src/routes/files.rs` (all backwards-compatible; `a11y/db` in separate commit `6f4df660b03`).
- Security: `html_message` keeps site-admin `read_messages` check and `<%` guard; `calendar_events` guards `file_association_access` and incoming URL rewrites before `clean_canvas`; `rewrite_api_user_content` checks authoritative `Attachment` `:download` policy via `canvas_policy::files_facts::load_files` and falls back on locked/restricted/deleted files so verifiers never leak; `page_views` signs JWT with `CanvasSecurity` key and skips XHR/unsupported modes.
- Cost: 08:53–11:17 UTC, 2026-11-27 | Targets moved: **149 cp10 requests** across 4 commits | Rust added: +1,317/-107 (incl. 3 Gate 1 scripts) | Slot 2 servers stopped; worktree & cargo dir removed.
