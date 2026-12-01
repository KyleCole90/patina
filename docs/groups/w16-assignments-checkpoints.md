# Wave 16: assignments-checkpoints (slot 6)

2026-12-01 03:30 to 11:40 UTC. cp15 requests moved: 7 of 20 (learning_object_dates checkpoints 5, convert_tag_overrides checkpointed 1, single_due_at 1).

## Commits
- `d7e9ef684c8`: checkpointed topic `PUT .../discussion_topics/:id/date_details` ports `prepare_checkpoints_dates` plus `DiscussionCheckpointUpdaterService` per checkpoint: overrides by id updated (ADHOC/section/group/course updaters, Rails version leads), the rest destroyed, Group and differentiation-tag creates, `unassign_item`, reply_to_entry `sync_with_parent` (parent availability dates). `convert_tag_overrides` ports `CheckpointedDiscussionOverrideConverter`. Fixes in shared `checkpoints.rs`: checkpoint dates skip fancy midnight (the services never call `infer_times`); non-ADHOC override destroys lead with `title`. GET date_details drops diff-tag titles in `checkpoints[].overrides` (Rails' `Checkpoint` serializes without `@current_user`).
- `0b399442b94`: dates the tray leaves out of the JSON (`undefined` keys) are not overridden, as in `apply_overridden_dates` (the show spec's request needed this). `single_due_at` uses the first applied override's due date (serializer).
- Shared: `CheckpointOverride` gained `unassign_item` and `absent` (one line each in graphql `ops_w12_writes.rs`); `CheckpointOverrideRow.overridden`. No new dependencies.

## Gates (t9 = HEAD d7e9ef684c8 + c2; table_tests ok)
- Gate 1 (`rust/scripts/assignments/w16/`): cp_lod 22/22 + DB STATE_OK (rows, versions, override versions, submissions, smart alerts). cp_convert 5/5 + STATE_OK. single_due 2/2 (To Do / Coming Up sidebar). Masks: ids. Normalized: `checkpoints` and `sub_assignment_due_dates` list order (Rails reads sub_assignments without ORDER BY; heap order after its many touch writes doesn't follow its statement order).
- Gate 2, rust/external: discussion_topic_show 35/0 both; discussions_edit_page 70/0 both; da_calendar_dashboard 16/0 both; module_selective_release_item_assign_to rust 94/3, external 94/4, all different UI-selection flakes (the 3 rust ones pass on rerun).
- Gate 3: t9 run 3049 `served="rust"`, 4 proxied; my one LOD fallback there is gate 1's own parent-visibility step.
- Gate 4: override updater due date broken -> `discussion_topic_show_spec.rb:491` fails.

## Left (not ported; reasons)
- LOD: parent `only_visible_to_overrides` change falls back before writes (parent save -> `update_submittable` topic save unported); Course override with omitted keys.
- `page mastery paths noop` (3): creates the page's Assignment (`apply_assignment_parameters`); no wiki-page assignment create port yet.
- `linked submittable or module tag` (3), `complex existing` (1), `test_mode sync SLM edge case` (1), `destroy cascading` (1, checkpointed topic delete from calendar): need `update_submittable`/topic destroy cascades.
- `create non-simple submission_types` (1, classic quiz build), `create non-UTC` (1, needs a tz database crate; i18n-auth slot may add one), `override relock` (1, inline `evaluate_all_progressions`), `moderated_grading` (1), `assign_peer_reviews` (1, rule 3: AssessmentRequest writes + reminders).

## Cost
Ruby covered: assignments row. Rust +829/-46 `.rs` over 2 commits, plus parity scripts. 10 release builds, 15-25 min each; the shared commit queue took ~70 min for c2. The first gate 4 showed the show spec's request still fell back (omitted keys), which c2 fixed.
