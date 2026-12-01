# w16 routes-grading-content (slot 7)

**Filtered list:** 166 unregistered or param-only routes for my 15 controllers in `rust/oracle/route-coverage.tsv`. 60 name an action the controller doesn't define, so they never answer, which leaves **106**. The full list and the dropped routes are at the top of `/scratch/wave16-leftovers/routes-grading-content/LOG.md`.

## Ported: 45 of 106
| routes | commit | gate 1 | gate 2 (rust / Rails-only) |
|---|---|---|---|
| `blackout_dates` index, show, new, create, update, destroy, course and account (12) | `0c58ed8912c` | 80/80, rows equal | coursepaces_modal_blackout + coursepaces_modal 46/46 / 46/46 |
| `wiki_pages#revisions_redirect` course+group (4), group `show_redirect` (1) | `f2609787934` | 34/34 | wiki_pages + enhanceable_content 33/33 / 33/33 |
| PATCH `context_modules`, `submissions` (assignment), `eportfolios` update (3) | `4e9d3e27e96` | PATCH = PUT case for case | module edit dialog + module actions + speedgrader comments 68/68 / 68/68 |
| `blank_submission`, `change_gradebook_column_size`, `/dashboard/data_exports` show/create/destroy (3), pv5 page_views query API (6), `/xsd/:version.xsd`, `quizzes#index` AMS globs (5), `assignment_groups#index` off the API, `quiz_groups` index/show/PATCH/destroy/reorder off the API (5), PATCH quizzes and quiz submissions (2) | `f3ff6d4f7e7` | 13+25+59+22+30+14, 38/46 twins | quizzes_teacher + question_reordering 19/19 / 19/19 |

Gate 3: every gate-1 request a ported route answers is `served="rust"` except the named fallbacks below. Gate 2 traffic: 3/3 blackout, 5/5 wiki, 73/74 PATCH-twin paths, 13/13 quiz paths.
Gate 4: with `blackout_dates` authorization skipped for index/show/new, 21 of 80 cases differ (every student, outsider and logged-out read).

Allowed differences: `context_modules#update` JSON key order (the ported PUT has it too). Gate 1 masks per-seed random values (uuids, `lti_context_id`, `secure_params`, CSRF tokens, nonces), seed wall-clock times, and ERB blank lines in HTML (as `layout-dashboard/http_diff.py`).

Shared helpers (`routes/grading_content.rs`): `serve_web` and `web_alias` serve a non-API JSON action only for a session login. Rails ignores a token off the API and redirects to `/login`. Refusals and `RecordNotFound` go to Rails, which renders an HTML page; those checks run before any write. A non-XHR answer gets `cache_buster` (`no-store`). The wiki redirect helper in `pages/html.rs` (shared with the course `show_redirect`) now also sends `cache_buster` and points a missing page at `/pages`, as Rails does.

## Left: 61
- **Pre-existing ported handlers differ from Rails** (fixing them belongs to the owners): PUT `quizzes/:id` and quiz `groups/:id` off the API answer refusals with 403 JSON (Rails renders a 401 HTML page) and logged-out requests with 401 (Rails redirects to `/login`). Quiz question update writes different `question_data`, so its PATCH twin (1) is left. `gradebook_uploads` new/show pages differ (cookie-consent script, form attributes, show redirects to the plural path), so the singular/plural aliases (3) are left.
- **External services or renderers:** `submission_comments#index` (wicked_pdf), `wiki_pages_api#ai_generate_alt_text` x2 (LLM), `new_quizzes#launch`/`#banks` (14, LTI launch), `anonymous_submissions` and `submissions` Turnitin/VeriCite/originality reports.
- **Not yet ported (no blocker, just not reached):** `apply_score_to_ungraded_submissions` and `update_final_grade_overrides` (Progress + job), `accessibility_queue_scan`, `assignment_groups` show/update/destroy off the API (their JSON differs from the API's), `anonymous_submissions` update/redo, `submissions#audit_events`, course- and account-scoped `submissions` resource routes, `context_modules` item_details/choose_mastery_path/item_redirect_mastery_paths, `wiki_pages#new` x2 (refusal page with RCE env), group `wiki` front page and `pages/:id/revisions`, `quizzes` read_only/submission_html/lockdown_browser_required, `quiz_submissions#index`, `eportfolios` reorder x2 and public feed, `eportfolio_entries` attachment/show, `/dashboard/data_exports` index (HTML), `users/:id/page_views` (HTML/CSV), PATCH `/page_views/:id`. `page_views#update` PUT was ported by another worker (`6e2865adb11`); I dropped my copy.
- `revisions_redirect` for a missing page and a group without a wiki still go to Rails: Rails builds the page URL with `to_url`, or creates the wiki first.

## Cost
| | |
|---|---|
| wall clock | 2026-12-01 12:20 to 21:45 UTC |
| Rust lines added | 1,057 added, 41 removed in `crates/` (0c58ed8912c 460, f2609787934 131, 4e9d3e27e96 8, f3ff6d4f7e7 458), plus 563 lines of gate scripts |
| shared-layer changes | `pages/html.rs` redirect helper; PATCH added to ported PUT routes; `quizzes/score_updates.rs` accepts PATCH |
| slowed by | 30 to 45 minute release builds under load 40-50; two commit refusals from an old worktree base; a route collision with a `PUT /page_views/:id` that landed meanwhile |
