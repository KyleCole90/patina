# w16 shared-errors

Rails' 404 and 401 pages are now reachable from every handler kind, the
duplicate 404 tails are one helper, and ErrorReport names Rails' PG:: class.

## What changed

| Commit | What |
|---|---|
| 0589ea4be8e | Shared piece: `page::error_pages::render_not_found` is the one 404 tail (quizzes/not_found.rs, discussions topic_not_found, groups_collab/before.rs, courses and calendar's not_found_in_context delegate to it). `render_unauthorized` (moved from files.rs) takes an `ErrorAt` (context, tab, no_context, page_no_cache). Any handler, including writes and Call handlers with no page request, returns `Fallback::NOT_FOUND` / `Fallback::UNAUTHORIZED` after noting an `ErrorAt` (`api::not_found_at` / `unauthorized_at`); `proxy::forward_parts` intercepts these sentinels (`error_pages::rescued`) and renders the page, the XHR 404 JSON, or ApiError::NotFound on /api/. `after_write::classes` maps any SQLSTATE to its PG:: class (pg_classes.rs, generated from errorcodes.def by scripts/shared-errors/gen_pg_classes.py) after AR's translate_exception list. dashboard's user-preference nickname read now raises Rails' 500 via `raised::db_err`. |
| dc6a2e67ee8 | groups_collab: groups create/update/destroy/add_user/remove_user, category index/create, collaborations and conferences writes answer Rails' 404/401 pages. |
| 0c3d6561406 | accounts brand_configs page_gate and call_gate. |
| 230bd4083f0 | modules: `web_unauthorized_in` (one 401 for the web write/actions files); update_item "tag not found" 404. |
| eff4b612655 | assignments edit missing/deleted 404 (with RCE env) and the rubric 404. |
| 82e36eb49bf | scripts/shared-errors gate 1 cases, seed and runner. |

## Fallback( counts (base 3a30ea8dc64 → after)

groups_collab 438→388, modules 372→370 (plus ~20 call sites through the
helper), assignments 721→714, accounts 353→350, quizzes 511→503,
discussions 393→390, files.rs 98→96. Counts on these trees include
other workers' changes since the base.

## Gates

- Gate 1 (writes set, ~50 requests × teacher/student/outsider/logged out +
  XHR): 233/250 identical, 167 served by Rust. The pre-change binary gave
  226/250, 46 by Rust. All 9 remaining diffs also differ on the baseline
  (conference success cache headers, delete 500, close logged-out; rubric
  200 headers and outsider cookie script; modules reorder key order).
  Forced missing user_preference_values table: 4/4 identical, student 500
  served by Rust with ErrorReport ActiveRecord::StatementInvalid /
  PG::UndefinedTable on both.
- Regression sets equal their area baselines: groups 139/139, courses
  111/115, accounts 262/289, quizzes nf (23 live-200 diffs, as before),
  discussions 128/131 with DB identical, assignments 16/16.
- Gate 2, both modes, release build: 18 spec files (groups/group
  categories/collaborations/conferences/context modules APIs, assignment
  edit, assignments, collaborations selenium, BBB, conference, context
  modules + teacher, theme editor, discussion topic show, calendar2 event
  create, group pages student/teacher) pass; 5 load-flaky assignments
  examples passed 5/5 on rerun.
- Gate 4 (own target dir, 404 status left at 200): 76 diffs vs 9.
- write-safety check.py: 0.

## Left, and why

- Other 404 copies (release_notes, chrome, info, accounts_extra, rubrics,
  ai_experiences, fuc_tail, files, users, login) and the outcomes /
  eportfolios / rubrics "404 error page" families: each has page-specific
  layout pieces; they can now move onto `render_not_found` one at a time.
- Category update/destroy 401: Rails shows no badge_counts and Rust wrote
  a content_participation_counts row; kept the fallback.
- Assignments borderless show and peer_reviews InvalidPage: different
  layouts, not gated here.
- API-path unauthorized sentinel falls back ("API unauthorized
  sentinel"): the API 401 body depends on the auth state per action.
- The generic `From<canvas_db::Error>` stays a fallback: with a table
  renamed, Rails still answers some APIs 200, so a blanket 500 is wrong.
