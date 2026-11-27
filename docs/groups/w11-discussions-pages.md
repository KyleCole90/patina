# Wave 11 discussions-pages (slot 10)

Moved ~62 cp10 proxied requests across 3 commits (`+1,306/-207` lines total, incl. parity scripts).

## Commits & cp10 counts
1. `98a831c4b82` — `page: add mobile_embed layout and Shell::load_allow_embed` (`+168/-47`, shared `page/`): adds `mobile_embed.html` template, `Page.mobile_embed`, and opt-in `Shell::load_allow_embed`.
2. `2a5dfda4139` — `discussions: serve mobile_embed show and edit pages` (`+230/-12`, **26 cp10**: `discussion_topics#show mobile_embed` 25 + `#edit mobile_embed` 1): enables `?embed=true` on course show/edit and fixes `DISCUSSION_TOPIC.URL_ROOT` to match Rails `named_context_url`.
3. `34c11b293f8` — `discussions/pages: sanitize HTML, att sync, wiki show/DA` (`+908/-148`, **36 cp10**): `CanvasSanitize` via `canvas_a11y::sanitize::clean_canvas` + pre-write `api_user_content` resolution (14), `discussion_topic#update` attachment publish sync (7), `wiki_pages#show` missing wiki & non-existent/deleted redirects with flash cookies (6), and linked-assignment wiki HTML + `enforce_assignment_visible` (9).

## Gates
- **Gate 1 (HTTP parity, incl. refused users)**: `http_diff_mobile_embed.sh` **11/11** identical (11/11 `served="rust"`), `http_diff_quick_wins.sh` **23/23** identical (all 20 non-SIS cases `served="rust"`).
- **Gate 2 (both modes, `SLOT=10`)**: `graded_discussion_nav_buttons_spec.rb` 6/0 vs 6/0 (70s rust vs 381s rails); `speedgrader_discussion_submissions_spec.rb` 40/0/3p vs 40/0/3p; `wiki_pages_spec.rb` 33/0 vs 33/0 (58s rust vs 74s rails); `discussion_topics_api_spec.rb` 248/1/2p vs 248/1/2p (266s rust vs 409s rails); `wiki_pages_api_spec.rb` 57/2 vs 57/2 (35s rust vs 39s rails).
- **Gate 3 (`served="rust"`)**: 1,531 rust hits in Target 1 selenium runs (0 `mobile_embed` fallbacks); 603 rust hits in Target 2a runs (0 `CanvasSanitize`, `attachment publish sync`, `missing wiki`, `non-existent page redirect`, or `wiki_page linked assignment` HTML fallbacks).
- **Gate 4 (negative control)**: Proven by initial failing parity runs that caught `DISCUSSION_TOPIC.URL_ROOT` mismatch (`DIFF edit_embed_teacher`), `fallback="layout param"` before `Shell::load_allow_embed`, and `fallback="api_user_content"` on discussion HTML writes before pre-write resolution.

## Remaining targets (cp10) & leftovers
- Group HTML (**103 cp10**): unblocked after `2c19c7f0b10` (`GroupShell`).
- `discussion_topics#show` student module progression + `context_module_action` (**22 cp10**), `add_entry`/`add_reply` (**19 cp10**): pre-written Gate 1 scripts archived in `/scratch/wave11-leftovers/discussions-pages/`.
- `discussion_topic#update assignment params` (14), `discussion_topics#edit sis_settings` (9, Gate 1 cases already in `http_diff_quick_wins.py`), `wiki_page linked assignment` API writes (3). Left on Rails: `wiki_page assignment_json overrides` (18, non-deterministic ordering in Rails).

## Cost
| Item | Value |
|---|---|
| Wall-clock (UTC) | `2026-11-27T08:53:13Z` – `2026-11-27T11:42Z` (incl. ~45m commit-lock waits & PG restart) |
| Shared-layer changes | `98a831c4b82` (`page/{mod,layout,shell}.rs`, `templates/mobile_embed.html`) |
| Security | Refused student/outsider/DA-hidden cases verified in both Gate 1 scripts; pre-write `api_user_content` prevents double-write fallbacks |
