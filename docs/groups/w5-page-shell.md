# Wave 5: page-shell (slot 11)

Gemini started this worker. A quota error cut it off about 2h20m into the box,
with its work uncommitted. Opus took over at 22:00 UTC on 2026-11-24, checked the
leftovers, and finished the gates. End: 00:25 UTC on 2026-11-25.

Commits: 6b72861a3b6 (Gemini: groups nav, nav collapse, user prefs) and
6e85ae0abb4 (the leftovers after checking). All of it is shared page-layer code
that this worker owns. Every change keeps existing callers working: the new
`Page` fields default to empty.

## Moved to Rust (cp4 counts)
- `first badge count for a student` (200) and `stale badge count`: the port
  computes `unread_submission_count_for` and creates or updates the row.
- `term subtitle` (126): `#section-tabs-header-subtitle`.
- `sub-account crumbs` (52): the ancestors the user can read, with `crumb_account_<id>`
  ids and the ellipsis at 3 levels or deeper.
- `brand account below the root` (92): accounts outside the root are skipped.
- `LTI tools` (part of 176): Quizzes 2 tools with no placements, plus `post_grades`
  and the quiz/discussion `index_menu` placements.
- Root `open_registration`, `enable_profiles`, `has_underage_users`.
- `masquerade permission check` (108): API `as_user_id` and session fake-student
  masquerade only.

## Still a fallback, and why
- Session masquerade as a real user. The port of `users#masquerade` (accounts-users,
  `routes/users/extra_actions.rs`) checks `become_user` against the masqueraded
  user, not `@real_current_user`. With session masquerade ported, "stop
  masquerading" returned 403, and `users_spec.rb:318` failed in rust mode. That
  handler has to change first.
- Masquerading as a user who has account admin rows (`has_subset_of_account_permissions?`),
  `course_admin_role_masquerade_permission_check`, cross-shard and deleted targets.
- `/api/session` (51). Dropped. Rails returns 404 during specs but 500 on an
  empty DB, and I could not confirm the body.
- Not started: `unported rows` (811), `user preferences` (261), `session state` (47).

## Gates
1. HTTP parity: `rust/scripts/page-shell/run.sh` 15/15 identical, 15/15 served by
   Rust, including a refused request (student as_user_id teacher, 401). page-parity
   on slot 11: 23/23 same. A first run straight after `--seed` diffed on CSP and
   `help_link_name`. This was stale Rails state; the rerun was clean.
2. Both modes, same failures in each: student_view_toggle 7/7, weights_on_gradebook
   46/46, assignments_peer_reviews_student 54/54, wiki_page_accessibility 22/22,
   users 15/15 (after the masquerade narrowing), grading_schemes 10/10,
   gradebook_mgp 6/6, dashboard 36/36, assignments_external_tool 10/11 (the same
   example fails in external mode too), sub_account_outcomes 14/25 (the same 11
   fail in external mode too). table_tests ok.
3. Rust-mode rerun of weights_on_gradebook, student_view_toggle and
   sub_account_outcomes: 641 served by Rust, 153 proxied. 0 of this worker's
   fallback reasons fired. cp4 had 74 on these files (term 42, crumbs 26, masq 6).
4. Negative control: with the term subtitle forced to `None`, the `[term]` case
   gave DIFF (14/15). Reverted.
