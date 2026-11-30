# Wave 14: assignments-writes (slot 2)

2026-11-30 03:30 to 15:45 UTC. cp13 requests moved: 19 (net 16; 3 topic PUTs now stop on new discussions reasons).

## Commits (cp13 requests)
- `e6e02ad9c80` (11): `assignment_json discussion_topic with attachment` (10): `CwPerm::load_with_files` and the nested topic's `prerender_discussions` on API show and on `serialize_assignment` (topic PUTs). batch_update title too long (1): Rails' 400, and when two items name one override, the errors repeat at each item (the same AR record). A repeated id otherwise falls back.
- `64166899b71` (shared, discussions `topics.rs`): falls back to Rails for locking a graded topic (`LockBeforeDueDate` 500) and for `assignment[group_category_id]` (moved onto the topic). These were wrong before, but hidden: the request used to fall back after its write and Rails redid it. Three of the ten PUTs above stop here now.
- `38415ff4c86` (1): API destroy cascades to a lone quiz (`soft_delete_quiz`).
- `079a00bcc24` (shared, modules): `tool_from_url_simple` is `pub(crate)` and re-exported.
- `2211030e6e4` (6): API create/update write LTI 1.1 `external_tool_tag_attributes` (url, new_tab, tool content_id) as the ContentTag, and `external_tool` is allowed as the only submission type.
- `8590e937a99` (1): a date update beside existing overrides; `fancy_midnight` stores `23:59:59.999999` like Rails (it stored `.000000`).

## Gates
- Gate 1 (`rust/scripts/assignments/w14/run.sh <t>`, twin fixtures plus `verify.rb` DB compares), final on t11:
  - dates_ov 7/7, ext_tool 12/12, destroy_quiz 5/5, ov_batch_update 13/13, all with DB OK.
  - dt_attachment 16/17 and dt_lock 2/3: the only diff is `error_report_id` on the lock 500, which both sides get from Rails.
  - Masks are twin ids only: `resource_link_id` hashes them, and created rows' `html_url`s carry new ids.
- Gate 2 (rust vs external, check-suite ids), same counts in both modes:
  - discussion_topics_api 245/0, assignment_overrides 89/0.
  - assignments_external_tool 10/0, assignment_edit 44/0, assignments_spec 118/0, no_tray 29/0.
  - create_edit_assign_to 22/0, batch_edit_dates 2/0, assignment_groups_api 53/0.
  - calendar2_agenda 26/0, after one stale-element flake at `:250` that passed on rerun.
- Gate 3: r9 had 2506 `served="rust"` and 33 proxied, r6 410/12, r11 1068/17. No proxied request carries a reason this wave fixed.
- Gate 4: with the `too_long` type broken, ov_batch_update was 11/13 and `assignment_overrides_spec.rb:1382` failed.
- These gates ran on HEAD `9b12cb3d83a` and later bases plus my commits. 13 later upstream commits touched none of my files.

## Blockers (stay fallbacks)
- LTI 1.3 tools: resource links and line items (3 requests). Peer-review cleanup when switching to an external tool (2).
- Areas not landed: `learning_object_dates` checkpoints (5; `DiscussionCheckpointUpdaterService`), page Mastery Paths noop (3; WikiPage save), linked-submittable saves (3; quiz/topic `update_submittable` callbacks), annotatable (2; files `clone_for`), quiz create (1), checkpointed topic web destroy (1), graded anonymous topic create (1; discussions validation order), `empty string integration_data` (1; shared `api/params.rs`).
- Nondeterministic: `assign_peer_reviews` (`sort_by { rand }`) and preloaded student_ids (no ORDER BY).
- Override module relock (1): the progression evaluation runs after the override write and can still fall back, so porting it would be a write-then-fallback.
- Not ported (1 each): `complex existing`, `moderated_grading`, non-UTC create (no chrono-tz).

## Cost
Ruby covered: assignments row, 22827 (13955) lines. Rust: +382/-19 `.rs` over 6 commits, plus parity scripts. Shared changes: the `topics.rs` fallbacks and the modules `pub(crate)`. No new dependencies. Release builds took 20-40 min each; one background commit was killed by my own timeout and landed from the queue anyway. I used `git stash` twice to rebase before the coordinator's no-stash rule; both pops restored my own diff.
