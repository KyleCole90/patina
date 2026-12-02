# Wave 16: masquerade-fallbacks (slot 2)

| Start UTC | End UTC | Rust crates | Commits |
|---|---|---|---|
| 2026-12-02T02:32Z | 2026-12-02T05:37Z | +720 / -467 (+1819 scripts) | `9fe25537fbc`, `74c4748615c`, `66b8c54a3aa`, `b9319746798`, `4581792fe43`, `2cdb0ef8502`, `7c0b666b5b0` |

Removed all **59** `Fallback("...become_user|masquerad...")` sites (58 at `e2cf0c72cda` + 1 added by `9840890ccbc` at `profile_api.rs:230`) plus 6 `auth.rs` `CtxError::Unsupported` sites. Zero matching sites remain (`git grep -n -i 'Fallback("[^"]*\(become_user\|masquerad\)' -- rust/crates` = 0).

**Commits (sites removed)**
- `9fe25537fbc` (4 + 6 `auth.rs` `Unsupported`): shared masquerade layer — `User#can_masquerade?` (`policy/user.rs`, `auth.rs`, `ctx.rs`: admin subset, `course_admin_role_masquerade_permission_check`, implicit `sis_pseudonym`), `SessionToken` masquerading (`session.rs`), `fake_student` `browser_locale` (`api/locale.rs`), masquerade bar avatars & bare layout (`page/layout.rs`, `layout.html`).
- `74c4748615c` (18): `routes/users/*` + `db/auth_rows.rs` (`ORDER BY position`): `users#masquerade` HTML 404/401 & JSON, `sortable_name`, `become_user_redirect` with extra params & `ruby_to_i`, real-user `terms_of_use` & `can_delete_tokens`.
- `66b8c54a3aa` (7): `routes/files*`: `replace=true` & `reset_verifier` via `auth::can_masquerade`, `real_user_id` claim in `safe_domain_file_url`, drop `file_session`/`media_objects` guards.
- `b9319746798` (4): `courses/invitation`, `modules/html_views`, `tool_item`, `speedgrader/page` + `Page::outer_frame` (`page/mod.rs`, `layout.rs`, `layout.html`) so SpeedGrader keeps `#fixed_bottom` with `no_headers`.
- `4581792fe43` (7): `auth/cc_extra` (`can_current || can_real`), `groups_collab` (`become_user_redirect`, drop `check_not_masquerading`), `inbox` (`for_masquerading_user` root-account scoping), `lti` (`SessionToken` real pseudonym + `current_user_id`).
- `2cdb0ef8502` (19) + `7c0b666b5b0` (label): `accessibility`, `calendar`, `ag_web`, `context_pages/undelete`, `dev_keys`, `discussions`, `eportfolios`, `graphql`, `pacing` (+ `IS_MASQUERADING`), `polls_ai`.

**Gates** (scripts in `rust/scripts/masquerade-fallbacks/{shared,users,files,pages,collab_inbox_lti,rest_graphql}_diff.py`, all run against Rails + Rust with unauthorized & logged-out cases):
1. Parity: shared 21/21 (20/20 Rust), users 20/20 (20/20 Rust), files 20/20 (20/20 Rust), pages 7/7 (4/4 masquerade Rust; 3 unauth/logged-out HTML proxy), collab/inbox/lti 16/16 (16/16 Rust), rest/graphql 22/22 (22/22 Rust).
2. Check-suite (both modes, 32 specs, 1,202 examples): 0 masquerade regressions; shared (`auth_spec`, `tokens_api`, `users_spec`, `student_view_toggle`), users (`user_profiles_api`, `profiles_api_controller`, `new_user_search`), files (`files_controller_api`, `media_objects_controller_api`), pages (`context_modules_external_tools`, `graded_discussion_nav_buttons`, `course_settings` 2 `fixDialogButtons` flakes passed 2/2 on rerun), area 4 (`communication_channels_api`, `conversations_api`, `collaborations_api`, `collaboration_json`, `communication_channels_spec`, `collaborations_teacher`, `group_categories_api`, `external_tools_api` 4 debug-only pre-existing `manage_assignments` `debug_assert!` panics at `launches.rs:187`), area 5 (`calendar_events_api`, `appointment_groups_api`, `developer_keys`, `discussion_topic_users_controller`, `eportfolios_api`, `polls_api`, `coursepaces_landing_page`, `coursepaces_modal_blackout`, `course_scan`, `history_api`, `assignments_admin`, `quizzes_teacher_students`). `canvas-policy` unit tests: 4/4 pass.
3. Served: shared 283/0, users 303/0, files 211/0, pages 746/3 (3 unauth HTML proxies), area 4 504/4 (unregistered), area 5 1176/0.
4. Negative control (`/scratch/cargo/w16-masquerade-neg`): inverting `allowed` in `auth::can_masquerade_with_pseudonym` fails `shared_diff.py` (8/21, 13 differ) and `spec/selenium/people/users_spec.rb:318` (1/1 fail, Rust serves `GET /users/:id/masquerade` 401). Reverted.

**Left**: None (0 matching `Fallback(` sites left).
**Shared changes**: `policy/src/user.rs`, `db/src/auth_rows.rs`, `web/src/{auth,ctx,session,api/locale,page/{mod,layout},page/templates/layout.html}`. No new dependencies.
**Slowed by**: musl 2 MiB debug stack overflow on HTML routes (fixed with `RUST_MIN_STACK=16777216`), 18m full `canvas-web` rebuild after adding `Page::outer_frame`, commit-lock waits.
