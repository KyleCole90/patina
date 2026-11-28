# Wave 12: page-shell (slot 3)

2026-11-27 15:21 to 2026-11-28 03:10 UTC. 9 commits, about 150 cp11 requests moved to Rust. Gate scripts are in `rust/scripts/page-shell/*_w12_diff.py`.

## Commits (cp11 requests)
- `0ee34503449` user preferences (11): `module_links_default_new_tab` (`:external` rows resolved) and `new_user_tutorial_statuses`. G1 8/8. G2 4 files (249 examples) pass in both modes.
- `4e59030d633` course state or root (15): quizzes index, show and edit on other roots, plus the missing `post_grades` check on quizzes#edit. G1 7/7. G2 16/16.
- `885c54cd70c` LTI tools (about 4): `file_menu`/`file_index_menu` on the files page; module tool links built like `to_query`. G1 7/7. G2 39/39. **G4**: breaking `file_menu` failed `files_v2/files_tools_spec.rb` (1/1), then reverted.
- `ba992a6c902` LTI tools (about 10): 1.3 tools with no placements. G2 `assignments_spec` 118/118.
- `c6d540f2546` jobs#index HTML (14, site admin shell and tabs), brand account (4, `BrandAccountChainResolver`), kill_joy (1), root services on settings (2), course_nicknames on courses#index (2), conversations `?embed` (1), LTI 1.3 nav tools with context controls and admin analytics (about 12), `X-HTTP-Method-Override` on files and folders (10), planner DELETE with a JSON body (1). G1 jobs 4/4, brand 6/6, services 3/3, nicknames 4/4, embed 3/3, override 5/5, nav 10 cases (pre-existing diffs only). G2 360 examples pass in both modes.
- `7a832b82f6f` non-HTML format (15): JSON-Accept XHRs to modules, grades and the dashboard render with `ENV = {}`, without the timezone, consent and foot scripts, and without context crumbs. 1.3 selection tools (about 5). The JSON-vs-HTML delta is the same on both servers (20 lines). G2 157 + 132 examples.
- `3b981420995` javascript_csp (1): `ENV.csp` on course settings. Display-hash control paths are now root first. G2 `course_settings_spec` 54/54 (the rerun; the first run had 4 flaky failures).
- `373d1ec0fab` LTI tools (2): 1.3 `ActivityAssetProcessor` tools. G2 12/12.
- `d46834ce3cb` user_preference_values (1): course home with nickname rows, and the course crumb uses the nickname. G2 36/36.

G3: for the specs above, the targeted fallback reasons (`LTI tools`, `non-HTML format`, `jobs#index`, `brand account`, `user preferences`, `admin_analytics tool`) dropped to 0. The only left are the deliberate refusal cases in G1.

## Left, with reasons
- `root locale, time zone or services`: `course_sections_spec` sets the root `default_locale: en-GB`, and rendering it needs the Rails i18n catalogue, which no area has ported (blocker). `admin_settings_tab_spec` saves root time zone Lima, and accounts#settings (slot 11) prints announcement times in UTC (blocked on that page).
- Found in other owners' paths, left to them: `course state or root` (courses#show, settings and users, assignments#new: those handlers read `shell.root`), `non-numeric id` and `api_find`, `no site admin`, `CSRF token`, `course time zone`, `non-form request body` (multipart discussion entries, slot 10).
- Pre-existing diffs seen in G1 and not mine: course home `unlock_at` `&nbsp;` and `&#39;` (slot 9), assignments `94.0` vs `94` (slot 7), grade_summary `original_points`/sections (slot 13), settings attribute order. `new_files_folders_spec[1:2:4]` is flaky in rust mode (listed rust-only in cp10).

## Shared-layer changes (backwards compatible)
`page/{shell,context,layout,env,env_helpers,nav,rce,mod}.rs`, `page/csp.rs` (new), `layout.html`, and db `nav_tabs.rs`, `unported.rs`, `courses_rows.rs`, `modules_html_rows.rs`. New `Req.html_format` field (I updated the 3 places that build or destructure `Req`). New `Page` fields (`js_env_from_view`, `context_crumbs`, `csp`) and `Shell` loaders (`load_k5_any_services`, `load_k5_nicknames`, `load_k5_csp`, `load_k5_observed_nicknames`, `AccountShell::load_site_admin`). One-line opt-ins in other owners' handlers (quizzes, files, settings, inbox, courses home and index, planner, jobs_v1).

| Cost | |
|---|---|
| Wall clock | 2026-11-27 15:21 to 2026-11-28 03:10 UTC |
| Ruby lines covered | chrome 2035 (1304 code), plus the layout and helper paths above |
| Rust lines | +1066 / -124 across the 9 commits (crates only) |
| Slowed by | release builds of 10 to 20 min at load 20 to 90, and stray spec runs sharing the slot DB |
