# w16 page-parity

Worker page-parity, slot 3. page-tools' gate 1 (124 cases) found Rust-served
pages that differ from Rails even without tools. Each is fixed at its root.

## Commits

- c61c0fcb79d db (shared): user folders get root_account_id 0 and an
  acts_as_list position, the root folder is inserted like Rails and touches its
  context, AUA keeps membership_type (`||=`), grades/planner queries use Rails'
  SQL shape, and nav gets `tabs_available(for_reordering: true)`.
- 2458331a830 gradebook: section JSON in as_json order, `save if changed?`
  preferences, grades AUA; grade summary's comments row only with details.
- 19bf7ea5953 accounts: the 401 page keeps the account context with no tabs,
  crumbs or cookie-consent head script; top_navigation fallback removed.
- d4ed3229922 courses: settings renders sub_navigation tools and CONTEXTS
  groups (fallback removed), lists hidden tools for reordering, orders hidden
  inputs like Rails; home and show API use Rails' AUA membership_type, home
  creates the wiki.
- 8220e057f60 assignments: assignment_menu tools in the more menu (fallback
  removed); AUA type from the context enrollment; the default group recomputes
  scores.
- 93033f32ce5 web: AUA on pages, outcomes and user files; planner groups SQL;
  group welcome escaping.
- 2eeb1aa7159 scripts: pages_diff quotes renamed ids, masks the conversation
  cache key, sorts tied options, DUMP=dir; dbchanges prints rows on count diff.

## Gates

- Gate 1 (Rails vs Rails control 124/124 both modes): TOOLS=0 88 -> 124/124
  identical (100 served by Rust); TOOLS=1 106 -> 124/124 (75 -> 90 served).
- Gate 2, external + rust, check-suite ids, 16 files (gradebook x2, student
  grades x2, course settings, courses, assignments x3, module menu tools,
  profile, dashboard, group pages, permissions, account settings, outcomes
  API): rust 569 examples, 0 failures; external 2 failures (gradebook_spec,
  course_settings_spec), not reproduced with Rust.
- Gate 3 (served counts from the server log) not measured separately; gate 1's
  served column is above.
- Gate 4 in /scratch/cargo/w16-page-parity-neg: settings back on the nav tabs;
  gate 1 flags tp and ap course/settings (2 of 6 settings cases).

## Left, and why

- "courses#show modules menu_tools" and the tabs API (routes/courses/tabs.rs)
  fallbacks: not reached this session.
- Gate 1 not yet extended to more page families.
- Settings for K-5 and horizon courses fall back ("settings sortable tabs").

## Cost

| | |
|---|---|
| Start / end (UTC) | 2026-12-02 / 2026-12-03T07:00Z |
| Rust lines | 25 files, +547 -367 |
| Shared changes | db crate helpers, page/nav.rs, page/context.rs |
| Slowed by | 30+ min release builds; a stale shared checkout (worked in a worktree) |
