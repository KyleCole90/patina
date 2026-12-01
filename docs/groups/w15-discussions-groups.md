# Wave 15: discussions-groups (slot 6)

Gate scripts: `rust/scripts/discussions-groups/` (`run_gate.sh NAME` for twin fixtures; `collab_masq.py`, `page_run.sh obs_setup.rb page_diff.py` share one DB). G2 runs check-suite ids only.

## Commits (cp14 requests moved: 12)
- `e95ad097010` shared, backwards-compatible: `Params::remove`, so a handler that routed on `_method` can drop it.
- `a8d5159f86d` (8): enrollment reject recomputes due dates (SLM) and falls back only for observers or group memberships (2); lock a graded topic past its due date (2); form `POST _method=put` on course topics and wiki pages (2); Web Conference Invitation from calendar events (1); sync `assign_unassigned_members` with nobody to place (1). G1 reject 4/4, lock 8/8, conf_invite 1/1 (294 DB lines). G2 rust and external: enrollments_api 221, dashboard_enrollment_state 12, discussion_topics_api 245, group_categories_api 70, calendar_events_api 269, calendar2_with_planner_notes 15, all pass. G3 1415 rust / 23 proxy; the target reasons left only on G1's own fallback probes. G4: not locking failed exactly discussion_topics_api :2082.
- `5d2b1d3adbe` (1): accept recomputes due dates, and REST accept the final score; GraphQL Accept/RejectEnrollmentInvitation now pass the shared guard. G1 reject.py 8/8 (23 lines); G2 enrollments_api 221, dashboard_enrollment_state 12.
- `113f0172c44` (2, coordinator item from files-submissions-lti): observer due_at patch, plus the course page's coming-up list. The cause wasn't enrollment_states: page_views checked `assignment_visible_to_user`, which Rails' `upcoming_events` doesn't; observers now skip it (their `overridden_for` dates come from observed students). G1 obs page parity 3/3; G2 da_calendar_dashboard 16/16 both modes, :138 served by Rust.
- `fb9d0597968` (1, page-shell's `masquerading`): collaborations#show while masquerading touches the row and redirects with the flash (`:warn`, no ErrorReport). G1 collab_masq 2/2; G2 collaborations teacher 5, student 4, form_teacher 3, both modes.
- `71edefc3a69` (1): reset_test_student for a test student with nothing to cascade, which is a named fallback otherwise. Creating a test student now also sets `password_auto_generated`, `lock_version` 1 and its submissions. G1 reset 1/1 (13 lines); G2 courses_api 427 both; course_settings 54 (rust :275 :433 :451 :399 and external :598 :209 failed once, then passed on rerun).

Allowed differences: twin fixture ids, lti uuids and the JWT signed over them, normalized in the scripts. Rails re-sends its session cookie on the Google oauth redirect; Rust doesn't (pre-existing; the flash is compared instead).

## Left (blockers)
- Cross-area: `become_user_id` (load_user's redirect plus `can_masquerade?`, inline in users/extra_actions.rs); roster own profile (users' `profile_show_own`); `non-form request body` (4: multipart file parts in `api::parse_params` plus Attachment creation, files); duplicating a checkpointed graded topic (needs `Assignment#duplicate` for checkpoints, refused by assignments' `duplicate_unsupported`).
- Rails nondeterminism or errors: assign_unassigned shuffle (8); `role not found` and lock before the due date (ErrorReport); graded dates or sections (w13); collaborations create/update (Google stubbed in the spec process); BBB, LLM summary and insight.
- Portable, not done: `group_category_id` (1). The spec's topic is ungraded with an attachment (assignment creation from `{}`, plus attachment associations copied to children). A graded-only version passed G1 5/5 and G2 245, but it moves no request, so it is archived, not committed. Also not done: the anonymous public-course topic page (1; Rails decides readability for a nil user after the page loads) and confirmations re_send (2, not in the check suite).

| Cost | |
|---|---|
| Wall time | 2026-11-30 21:15Z to 2026-12-01 03:55Z |
| Rust lines | crates +500 / -32, scripts +521 |
| Shared-layer changes | `api/params.rs` (e95ad097010); `pages.rs` override route; `notifications.rs` template; `serializers/assignment.rs` and `dashboard/page_views.rs` (observer) |
| Slowed by | 20 to 25 minute release links; two fixtures needed a pseudonym or token workaround |
