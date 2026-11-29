# Wave 13: page-shell (slot 2)

2026-11-29 17:00 to 19:50 UTC. 4 commits moved 31 cp12 requests to Rust.
Gate scripts: `rust/scripts/page-shell/{rcs_group,global_nav,sub_nav}_w13_diff.py`, `rust/scripts/anon/http_diff.sh`.

## Commits (cp12 requests)
- `de1616c57bf` `rcs services jwt group context` (21): the RCS JWT `workflow_state` for a Group context. Usage rights come from the group's course or account, and `can_create_pages` from the group wiki's `create_page`. G1 11/11 (claims decrypted and compared). G2 discussions_new_page, discussion_group_submit, groups_pages_student/teacher: 163/163 in both modes. G3 1719 rust / 7 proxy, 0 for this reason.
- `e94cda44a52` `LTI tools` (3, `/`): renders `global_navigation` tools in the header (`_global_nav_menu_items`), with the admins visibility check (`manage_course_content_*` on the root, or `Course.manageable_by_user`). G1 15/15. G2 navigation and new_navigation 21/21 in both modes. G3 253 rust / 0 fallbacks. **G4**: returning no tools failed `navigation_spec:95` and `new_navigation_spec:60` and `:127`. Reverted.
- `95c8170fab4` `LTI tools` (4, `/courses/N`): renders `course_home_sub_navigation` links on course home (slot 5's `home_html.rs`, which fell back). G1 16/16. G2 courses_original 26/26 plus the nav specs, in both modes. G3 437 rust / 1 proxy (`courses#show k5 embed`, not mine).
- `2e2ea062f92` `page without a login` (2 + 1 redirect): logged-out syllabus. It uses the anonymous shell when a nil user may `read`, and redirects to login when a nil user has neither `read` nor `read_syllabus`. The Syllabus crumb is now plain text, as in Rails (`add_crumb` has no url), for logged-in users too. That diff was there before this commit. G1 anon 26/26. G2 syllabus_teacher and syllabus_features 14/14 in both modes.

## Left, with reasons
- `LTI tools` sessionless_launch (6, external_tools_api_spec `tool_with_everything`): that tool has every placement, so the shell gate would need every placement modeled (user_navigation, top_navigation, settings sub-nav, and others).
- `page without a login`: wiki show (2) and course home k5 (1). Discussion show (1) and files (1) still proxy in cp12. Wiki show needs an optional user threaded through `eval_wiki_and_page_rights`, `eval_page_locked_deep` and `render_mark_as_done` in `pages/html.rs` (slot 6). public_syllabus without `read` (`syllabus_user_content` with `is_public`) still falls back.
- `student view user` (9): raised in course home and roster (`courses/home_html.rs`, `courses/html.rs`, slot 5). The page layer already handles student view.
- `user locale, time zone or pronouns` (8): es/en-GB locales need the Rails i18n catalogue (blocker). Non-UTC user time zones need each page (assignments, wiki, dashboard planner) to opt in once it formats times in that zone.
- `login/canvas custom brand_config` (5), `session state` theme editor (4): a brand config changes the layout's brandable CSS for its md5. The shell refuses every brand config (users-accounts area). `session state` `/` (3) is the microfrontends release tag override (slot 8).
- `external/specialized login provider` (6): CAS ticket validation calls an external CAS server (blocker). `/login/otp` is a 500 on Rails itself.
- `non-form request body` (5) are multipart writes owned by discussions and submissions. `course state or root` (4) is raised in courses and wiki handlers on other roots.

## Shared-layer changes (backwards compatible)
`page/rce.rs` (group branch), `page/shell.rs` (`Shell.global_nav_tools`, `GlobalNavTool`), `page/context.rs` (`tools_supported` accepts the two placements), `page/layout.rs` and `nav_header.html`, db `page_env_store.rs` (`group_context_wiki`, `has_manageable_course`), `auth/login_redirect.rs` (`anon_course_grants`). Handlers owned by others: `courses/home_html.rs` (sub-nav links) and `assignments/pages.rs` (syllabus).

| Cost | |
|---|---|
| Wall clock | 2026-11-29 17:00 to 19:50 UTC |
| Rust lines | +361 / -23 in crates, +384 gate scripts, 0 deps |
| Slowed by | 15 to 20 min release builds at load 20; a "Text file busy" binary copy that silently kept the old binary for one G1 run (caught and rerun) |
