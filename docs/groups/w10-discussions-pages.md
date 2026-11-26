# Wave 10: discussions-pages (slot 10)

Started ~19:35 UTC, wrapped up ~23:47 UTC (including ~1.5h total waiting on the shared `commit-paths.sh` lock).

## Done (~110 cp9 requests moved)

1. **Course discussions/announcements unauthorized HTML & tab-disabled redirect** (`3c3986e3b6a`):
   - `discussion_topics#index unauthorized HTML` (32), `announcements#index tab disabled` (3), plus unauthorized HTML on `announcements#index`, `discussion_topics#show`, `new`, `edit`, and `insights`.
   - Renders full-layout `shared/unauthorized` (401) in `routes/discussions/pages.rs` with zero shared `page/` changes: `ms_office?` / `Referer` guards, unpublished-course `401_unpublished.svg`, public-course message, `?embedded=` (`<h3>` + `embedded` body class), `store_location` (`return_to` session cookie), and exact `Cache-Control` (`no-cache` on halted `before_action` vs `no-store` + `Pragma: no-cache`).
   - Adds 302 + `flash[:notice]` redirect when the announcements tab is disabled.

2. **Blueprint course UI, master course restrictions & wiki pages index unauth** (`cafedc59529`):
   - `blueprint course UI` (21), `master course restrictions` (9), `wiki_pages#index not authorized or tab disabled` (5) = **35 cp9 requests**.
   - Removes blueprint guard on `front_page`, `index`, `show`, `edit`, and `revisions`; populates `MASTER_COURSE_DATA` (with `default_restrictions` on master) and `master_course_api_restriction_data` on both `wiki_pages_api#index` and HTML `ENV["WIKI_PAGE"]`.
   - Redirects with `flash[:warning]` on locked child-course `wiki_pages#edit` and non-editor `edit`; reuses `render_course_unauthorized` / `redirect_course_tab_disabled` in `wiki_pages#index`.

3. **`api_user_content` HTML5 fragment/file URL rewriter & course-root CSP guard** (`9bd46ef35f3`, `b4c7da75d13`, `c8c05eaedd4`):
   - `api_user_content url/media rewrite` (29) + `api_user_content html rewrite` (11) = **40 cp9 requests**.
   - Adds pure `canvas_a11y::user_content` (`html5ever` fragment parser/serializer, `add_lazy_loading`, `@toplevel_regex` file URL extraction, `UrlProxy` `data-api-endpoint`/`data-api-returntype` rewriting) with 9 passing unit tests + 2 fixture tests.
   - Wires `resolve_api_user_content` into wiki page `show`, `edit`, and `index?include[]=body`, and adds `guard_course_root_csp` on wiki page HTML views.

## Gates

1. **Gate 1 (HTTP parity, incl. refused users)**:
   - Target 1: `rust/scripts/discussions-pages/http_diff_unauth.sh` — **15 of 15 identical**, 15/15 `served="rust"`.
   - Target 2: `rust/scripts/discussions-pages/http_diff_blueprint_pages.sh` — **16 of 16 identical**, 16/16 `served="rust"`.
   - Target 3: `rust/scripts/discussions-pages/http_diff_api_user_content.sh` — **14 of 14 identical** (11/14 `served="rust"`, 3 `instructure_inline_media_comment` cases fall back as intended).
2. **Gate 2 (`both-modes.sh --only "external rust"`, slot 10)**:
   - Target 1: `discussion_permission_spec.rb` (64/0 vs 64/0, 451s -> 100s), `announcement_permission_spec.rb` (27/0 vs 27/0), `announcements_student_spec.rb` (10/2 vs 10/2, identical 2 non-check-suite failures).
   - Target 2: `blueprint_banner_spec.rb` (6/0/1p vs 6/0/1p), `master_course_pages_spec.rb` (2/0 vs 2/0), `blueprint_lock_spec.rb` (12/2/1p vs 12/2/1p, identical 2 non-check-suite failures), `blueprint_pages_spec.rb` (1/0 vs 1/0), `child_course_pages_spec.rb` (4/0 vs 4/0), `course_wiki_page_student_spec.rb` (2/0 vs 2/0), `wiki_and_tiny_student_spec.rb` (5/2 vs 5/2, identical 2 non-check-suite failures).
   - Target 3: `spec/apis/user_content_spec.rb` (57/0 vs 57/0, 328s -> 57s), `enhanceable_content_spec.rb` (3/2 vs 3/2, identical non-check-suite failures), `content_security_policy_spec.rb` (2/0 vs 2/0 after adding `guard_course_root_csp`), `youtube_migration_spec.rb` (4/0 vs 4/0), `user_content_post_processing_spec.rb` (12/0 vs 12/0).
3. **Gate 3 (Rust logs)**:
   - Targets 1 & 2 run: 884 `served="rust"` (315 on discussions/announcements/pages routes), 0 fallbacks for any ported Target 1/2 reason.
   - Target 3 run: 137 `served="rust"`, only 5 remaining `api_user_content url/media rewrite` fallbacks on pages (non-admin file auth / media comments).
4. **Gate 4 (negative control)**: not run (timebox).

## Left (largest first)

- Group HTML shells (103 total: `announcements#index` 25, `group page shell not ported` 23, `discussion_topics#show` 22, `#index` 20, `#new` 11, `#edit` 2) — waiting on shared `GroupShell` in `page/`.
- `discussion_topics#show` / `#edit` `mobile_embed` (25 + 1 = 26) — needs small `page/` addition; drafted `mobile_embed.html` saved in `/scratch/wave10-leftovers/discussions-pages/mobile_embed.html`.
- `wiki_page assignment_json overrides` (18) — **non-deterministic in Rails** (`AssignmentOverrideApplicator` has no `ORDER BY`); kept as fallback intentionally.
- `discussion_topic#update assignment params` (14), `discussion_topics#show student module progression` (14, calls `ContextModule#evaluate_for` side effect), `wiki_page linked assignment` (12), `discussion_entry#add_entry` / `add_reply` broadcasts/streams/submissions (10 + 9).
- Quick wins for next wave: `discussion_topics#edit sis_settings` (9), `CanvasSanitize` in `pages/json.rs` (7) + `discussions/topics.rs` (4) using newly landed `canvas_a11y::sanitize::clean_canvas`, `discussion_topic#update attachment publish sync` (7), `wiki_pages#show non-existent page redirect` (4) + `missing wiki` (2).

## Security notes

- **Latent blueprint lock bug fixed**: `routes/pages/api_handlers.rs` (`update`, `destroy`, `revert`) previously checked `migration_id.starts_with("mc_")` instead of Rails' `MasterCourses::MIGRATION_ID_PREFIX` (`"mastercourse_"`). Fixed to `"mastercourse_"` so blueprint child lock restrictions are enforced on API writes.
- **Course-root `javascript_csp` gap closed**: Gate 2 (`content_security_policy_spec.rb`) caught that `Shell::load` only checks `javascript_csp` on `domain_root_account`, not on `course.root_account_id` when `CourseShell::load_any_root` serves a course in another root account. Added `guard_course_root_csp` across wiki page HTML views so CSP-enabled root accounts stay on Rails with their `Content-Security-Policy` header.
- **`api_user_content` file authorization**: Never widens attachment access; Rust only rewrites file URLs when `is_file_admin || (att.context_type == "User" && att.context_id == viewer)` and falls back on deleted attachments or non-admin access checks.

## Cost

- **Window**: 19:35–23:47 UTC (slot 10, `canvas_test_10`).
- **Commits & Rust delta**:
  - `9bd46ef35f3` (`canvas-a11y`: +576) + `b4c7da75d13` (`a11y/src/lib.rs`: +1) — shared crate addition.
  - `3c3986e3b6a` (`routes/discussions*` + diff scripts: +581/-18).
  - `cafedc59529` (`routes/pages*` + diff scripts: +583/-21).
  - `c8c05eaedd4` (`routes/pages*` + diff scripts: +190/-76 Rust, +diff scripts).
- **Shared-layer changes**: only `canvas-a11y::user_content` (pure library + `register-line.sh`). Zero edits to `page/`.
- **Slowdowns**: shared tree `page/` had concurrent uncommitted edits (used private worktree `/scratch/wt/w10-discussions-pages`, removed on exit); 7–11 min musl builds under load ~20–40; long `commit-paths.sh` lock wait (~1.5h across 4 commits).
