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
