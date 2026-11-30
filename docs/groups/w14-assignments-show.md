# Wave 14: assignments-show (slot 1)

2026-11-30 08:30 to 13:45 UTC. 5 cp13 proxied requests moved, over 2 code commits.

## Commits (cp13 requests moved)
- `3d4a8229fab` (shared, `user_content.rs` + a11y): `rewrite_html`, the HTML-page `user_content` (HtmlRewriter files handler, then `UserContent.escape`). It reuses `rewrite_in`'s file resolution and skips the API-only steps. It is additive: no existing caller changes. It falls back on object/embed, equation images, media comments and `precise_link_replacements`.
- `a4894d08207`:
  - `assignments#syllabus html view` (1): bodies with file links go through `rewrite_html`, with `location: course_syllabus_<id>` only under `disable_file_verifiers_in_public_syllabus`.
  - `HTML 404 error page` (1): `show_moderate`'s RecordNotFound renders the course 404 page. Crumbs are cleared, `session[:last_error_id]` is written as nil, and the response has `cache-control: no-cache`. A referer, an xhr, or session state still falls back.
  - `external_content#success html view` (2): the `external_tool_dialog` resource-selection `lti_launch_url` return (one LtiLinkItem), rendered without headers. Any other param set falls back.
  - `module mark done` (1): `module_items_visible_to` filters an assignment's tags all together, so more than one active tag never infers an item.
- `5aaca343ddd`: the parity scripts, in `rust/scripts/assignments-show/`. `rust/scripts/assignments/w14/` belongs to assignments-writes, whose committed `run.sh` uses the `twin_diff.py` I left there untracked.

## Gates
- Gate 1, on r4 (HEAD `fbd5bef220f` plus mine; no upstream changes to my files): syllabus 4/4, moderate404 3/3, mark_done_multi 5/5, ext_success 2/2. Full-page compares in 404/ext; one normalization: Rust pages drop the newline after `</html>` (shared layout, minijinja).
- Gate 2, check-suite ids, rust vs external, same results in both modes: assignments_spec 118/0, syllabus_features 5/0, syllabus_teacher 9/0, content_migrations 20/0, new_content_migrations 18/0, context_modules_student (performance_update) 93/0. Two earlier runs were invalid: they overlapped on canvas_test_1, and `Account.ensure_dummy_root_account` raced (its `rescue ActiveRecord::UniqueConstraintViolation` is a NameError on Rails 8).
- Gate 3, Rust log over those runs: 150 `served="rust"` and 6 proxied. The proxied requests were page-shell's `user locale, time zone or pronouns` (4) and `#show external_tool` (2).
- Gate 4, from the pre-fix r2 build: moderate404 0/3 (`active_context_tab` null) and ext_success 0/2 (left side rendered).
- `table_tests` pass.

## Blockers (stay fallbacks)
- `#show external_tool` (14): `content_tag_redirect` needs an LTI 1.1 HTML launch for assignments. That means the outcome params, `lis_result_sourcedid`, `ext_lti_assignment_id`, `custom_canvas_assignment_*` and the tag's resource link, plus the lti_header, rubric partials, sequence footer and the teacher and student ENV. Rust's HTML launch builder (`routes/lti/launches.rs`, grading-lti-quizzes) is private and has no assignment params; only the API sessionless builder does. Blocked on the LTI area exposing an assignment-capable HTML builder.
- `homework_submission external tools` (2): `EXTERNAL_TOOLS` needs `external_tool_json` through `routes/lti/external_tools.rs`'s private `serialize_tools`, which is tied to the API `Env`. Same dependency.
- `plagiarism or annotation or asset_processor` (2): LTI asset processors (LTI area).
- `complex override table` (6), `module overrides` (5): Ruby's unstable `sort_by` over rows with no ORDER BY (w13). `V2 modules reload 500ms debounce` (4): a timing fallback left to the coordinator.

## Cost
Rust +213/-16 over the 2 code commits, plus 302 lines of parity scripts. Shared change: `user_content.rs` and `a11y/user_content.rs` (above). No new dependencies. Slowed by 20-40 min release builds under load, and by two invalid gate 2 runs (overlap, then the dummy-account race).
