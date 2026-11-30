# Wave 13: assignments (slot 1)

2026-11-29 17:00 to 21:05 UTC. 53 cp12 proxied requests moved, over 2 commits.

## Commits (cp12 requests moved)
- `816cd07b307` (50): #show sanitizes an outcome criterion's long_description, and prints Float rubric `min_points`/`mastery_points` as Ruby does (17). A graded topic with a file nests in assignment_json (9). Section overrides on the discussion edit page (6). Observer all_dates (4) and checkpointed all_dates (3), where a `SubAssignment` skips the teacher "most lenient" due date as Rails' `is_a?(Assignment)` does. Overrides batch_update write (4): it recomputes SLM inline in test mode, and override dates also read Ruby `Time#to_s`. Web create with `new_quizzes_*` (7). **Shared change:** `serializers/src/discussion.rs` merges the new `AssignmentRows::discussion_files_scope` into its files scope, so callers load file facts for nested topic files. It's additive, and any caller without file facts still falls back.
- `f58837dd8d4` (3): API create with `new_quizzes_quiz_type`/`new_quizzes_anonymous_submission` (`always_complex`). A JSON `false` counts as blank, matching `.present?`.

## Gates
- Gate 1, final on r7/r9 (HEAD plus mine; my files had no upstream changes). Scripts are `rust/scripts/assignments/w13/run.sh <target>` (twin courses, plus `verify.rb` DB compares) and `show_outcome_rubric/http_diff.sh`. Results: show_outcome_rubric 8/8, dt_attachment 5/5, dt_edit_section 2/2, ag_all_dates 12/12, ov_batch_update 11/11 + DB, web_create_nq 7/7 + DB. Two normalizations:
  - `all_dates` order: Rails concatenates `assignment.sub_assignments`, which has no ORDER BY.
  - `resource_link_id` is masked: it hashes twin-specific ids.
- Gate 2, rust vs external: the same counts and failures in both modes for every file:
  - assignments_rubrics 33/0, assignments_student 35/0, assignments_quiz_lti 2/0, da_assignments 21/0, da_quizzes 21/0, assignments_da_index_student_observer 5/0, discussions_edit_page 70/0.
  - discussion_topics_api 248/1 (`:4148` fails in both modes), assignment_overrides 103/1 (`:906` fails in both), assignments_spec 122/3 (`:1318`, `:1326`, `:1415` fail in both).
  - context_modules_teacher and its performance_update copy: the checkpoint example `[1:1:1:38:3]` fails in both modes, because `stub_const` can't reach an external server.
  - module_selective_release_item_assign_to: `:744` and `:983` failed once in rust mode and passed in both modes on rerun.
- Gate 3: the r9 log shows 1530 `served="rust"` and 7 proxied. The proxied requests were checkpoint date_details (4), #show external_tool (2) and convert_tag checkpointed (1). All 9 `POST /courses/:id/assignments` were served by Rust.
- Gate 4, from my own pre-fix builds:
  - r2 without the Float fix: show_outcome_rubric 2/8 (`min_points` `0` vs `0.0`).
  - r3 without the SubAssignment rule: ag_all_dates 7/8 (teacher checkpoint due_at).
  - r8 with JSON `false` treated as present: web_create_nq 4/7 plus a DB diff.

## Blockers (stay fallbacks)
- LTI area: #show external_tool (14; launch nonce and signature), and `external_tool_tag_attributes` writes (8; ContentTag content plus 1.3 resource links and line items).
- Nondeterministic Rails: complex override table (6) and module overrides (5), because `dates_hash_visible_to` sorts with Ruby's unstable `sort_by` over tied nil module-override dates. `V2 modules reload 500ms debounce` (4) is a deliberate timing fallback.
- Discussions/checkpoints: `learning_object_dates update assignment checkpoints` (5) needs the override-syncing `DiscussionCheckpointUpdaterService` (ADHOC/section/group parent and child overrides). `convert_tag` checkpointed (1).
- Not done (cost): page Mastery Paths noop (3; `apply_assignment_parameters` page sync and versions), destroy cascading linked items (3; quizzes/discussions/modules), toggle_mute (4; submissions-writes), linked submittable updates (3), plus the 1-2 request tail listed in `fallbacks-by-area.tsv`.

## Cost
Rust +470/-50 (.rs over the 2 commits), parity scripts +510. Shared change: `discussion.rs` (above). A new store fn `set_assignment_settings`. No new dependencies. Slowed by 20-30 min release builds per iteration, and by a spec run sharing the slot DB with a parity run once, which wiped the fixtures.

## Pass 2 (2026-11-29 21:10 to 2026-11-30 ~02:30 UTC): 17 more cp12 requests
- `0562329fbda` (shared, speedgrader): `assignment_base_as_json` is `pub(crate)`, so toggle_mute can render the same AR `as_json`.
- `671cfe3df3d`:
  - Unmute (4). `unmute!` saves `muted` with its version (lead `context_id, muted, context_type, title, points_possible, workflow_state`), touches the group and the course, then runs `post_submissions` and `ensure_post_policy`, and renders `{"assignment": …, anonymize_students}`.
  - API destroy of a lone graded topic's assignment destroys the topic too (2; reuses the discussions area's `soft_delete_topic`).
  - The "Assignments" crumb is now a path on every assignments page, as Rails renders it: index, show, edit, new and moderate had full URLs. That was a correctness fix with no fallback count.
- `611d3069ee7`: #index with the Assignments tab hidden redirects with Rails' flash, using the shared `redirect_course_tab_disabled` (1). #show adds `mastery_scales_js_env` on the classic teacher and student pages (1). The classic student page names comment authors by `can_read_author?` (1).
- `4bc5779a5c9`:
  - `do_auto_peer_review` singleton job on API create and update (2).
  - MarkDonePresenter: `CONTEXT_MODULE_ITEM` plus the classic mark-as-done button, with the item inferred (1).
  - `noop_id` cast (1).
  - ADHOC override update answers with the preloaded `student_ids` and recomputes grades inline when `only_visible_to_overrides` (1).
  - Account members may reweight groups that have closed grading periods (1).
  - An API update ignores `assignment[quiz_lti]` (2).
- Gate 1, final on HEAD plus mine (`cs-p15`), all identical with DB compares:
  - toggle_mute 5/5, destroy_topic 4/4, crumbs 18/18, show_tail 4/4, auto_peer_review 4/4 (delayed_jobs rows compared), mark_done 5/5, noop_override 4/4, ov_regrade 1/1, ag_closed_gp 4/4, update_quiz_lti 2/2.
  - Normalizations: twin ids only. In show_tail and mark_done, `current_user` and `user_cache_key` are dropped, because small comment ids collide with digits inside them.
- Gate 2, rust vs external, same counts and failures in both modes:
  - moderated_marking 30/0, calendar2_agenda 26/0, assignment_edit 44/0, assignments_rubrics 33/0, assignments_peer_reviews 30/0, student_view_toggle 7/0, assignments_student 35/0, discussions_new_page 59/0, discussions_edit_page 70/0.
  - assignments_spec 122/3 (`:1318`, `:1326`, `:1415`), assignment_groups_api 57/4 (`:146`, `:653`, `:701`, `:1358`), assignment_overrides 103/1 (`:906`), context_modules_student (performance_update) 94/1, no_tray 31/2.
  - Three examples failed once in rust mode and passed in both modes on rerun: calendar2_agenda `:291` and assignments_student `:305` (both a Selenium bad-element-URI driver error), and assignment_edit `:888` (a UI wait).
- Gate 3: every request in these runs was `served="rust"`, apart from the blockers below.
- Gate 4, from my own pre-fix builds:
  - cs-p1 without the `assignment` root: toggle_mute 3/5.
  - cs-p3 with the wrong version lead: a DB diff.
  - cs-p9 casting "abc" to 0: noop 2/3.
  - cs-p13 before the preloaded `student_ids`: ov_regrade 0/1.
- Pass 2 blockers:
  - Mastery Paths page noop (3): `apply_assignment_parameters` creates an assignment, saves the WikiPage (page versions, pages area) and then runs the override update.
  - Linked-submittable updates (3): `update_submittable` saves the topic (`send_to_stream` regeneration, materialized view) or the quiz, from the discussions and quizzes areas.
  - The checkpointed-topic web destroy (1; the discussions checkpoint cascade).
  - `empty string integration_data` (1): Rack parses a valueless `key` as nil, but the shared `api/params.rs` (page-shell) gives "".
  - annotatable creates (2; files `clone_for`).
  - Quiz and external-tool creates (2; quizzes and LTI areas).
  - A non-UTC create time zone (1; no chrono-tz dependency).
  - Not investigated: `complex existing` (1) and `dates with overrides` (1).
