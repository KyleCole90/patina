# Wave 16: assignments-tail (slot 6)

2026-12-01 12:10 to 20:40 UTC. cp15 requests moved: 14 of 16 (the brief's 15 plus ordering-graphql's UpdateDiscussionTopic handoff).

## Commits
- `9f408063538` (shared, discussions) `topic_stream` reachable from assignments.
- `3223c35af28` (shared, modules) dependent progressions re-evaluate the rows loaded before Rails' `update_all`, which bumps `lock_version`; `recompute_slm_for_assignments` (every student, `update_grades` as asked).
- `739c567ed53` (shared, calendar) `rails_preferred_name` (`TimeZoneHelper.rails_preferred_zone`).
- `75bb422c438` (shared, db) `RowAttrs::in_zone` (TimeWithZone in a non-UTC `Time.zone`) and assignable virtual attributes. Defaults unchanged.
- `a5cebce1b39` assignments: `update_submittable` saves the linked classic quiz or topic (linked submittable 3); a REST save of a checkpointed parent when nothing syncs (complex existing 1); Mastery Paths page gets its Assignment then the date update (page noop 3); `online_quiz` creates build the quiz (non-simple 1); override updates relock modules and run `run_if_overrides_changed!` inline in test mode (relock 1); moderated grading turns on with its audit event, manual posting and selections (moderated 1); `assign_peer_reviews` HTML (rule 3); creates in the user's zone via the existing TZif reader, no new crate (non-UTC 1); destroy of a checkpointed topic's parent cascades through its sub-assignments and topic (destroy cascading 1). Gaps found and fixed on the way: lockdown browser `settings` (every index-page edit), `lti_resource_link_*` virtuals in versions, due date smart alerts on create/update/destroy, destroy no longer deletes overrides (Rails keeps them), `acts_as_list` positions count every row, date_details SLM runs inline in test mode.
- `1596982d6d7` `assign_peer_reviews` JSON answer, the form the peer reviews page sends (assign_peer_reviews 1).
- `b47d3519c39` parity fixtures `rust/scripts/assignments/w16tail/` (`run.sh <target>`; copies the fixture into the web container).

## Gates (b7 = HEAD `45c2b940984` + these changes; table_tests ok)
- Gate 1: linked 7/7, mastery 5/5, relock 2/2, moderated 3/3, peer 3/3, tzcreate 3/3, destroy 3/3 HTTP identical, all STATE_OK (rows, versions, quiz/page versions, overrides, events, selections, scores, alerts, progressions, jobs). Allowances: version YAML key order (Rails writes touched attributes first); stream item data and WikiPage versions compared parsed (shared builders: plain timestamps, no anchors); peer pairing by invariants from two Rails runs (counts per reviewer/reviewee, no self or duplicate reviews); AssessmentRequest uuid masked. Fallbacks during gate 1: invalid final grader (Rails' 400 body) and the unauthorized HTML page, both before any write.
- Gate 2 (check-suite ids, 13 files, 494 examples): external 493/494, rust 491/494; rust's 2 agenda failures were Selenium URI errors and pass on rerun; `calendar2_month_spec.rb:388` fails in both modes.
- Gate 3: 6043 `served="rust"`, 5 proxied during the rust run: SLM edge (below), UpdateDiscussionTopic unpublished/overrides (graphql area), `submissions#show plagiarism`, `assign_peer_reviews` JSON.
- Gate 4: quiz save keeping the quiz's title -> `assignments_quizzes_spec.rb:71` fails (expected "Retest!", got "Testy!"); reverted.
- JSON follow-up (b8): peerjson 2/2 + STATE_OK, peer 3/3, `assignments_peer_reviews_spec` 30/0 rust; the cp15 example is served by Rust.

## Left
- `assignment update test_mode sync SLM edge case` (1, discussions_edit_page): UpdateDiscussionTopic on a checkpointed topic changing overrides. Rails recomputes inline per override save and per checkpoint, creating sub-assignment submissions (`create_sub_assignment_submissions`) and setting their `lti_id`; the Rust SLM port has no checkpoint branch.
- UpdateDiscussionTopic graded to ungraded with overrides (ordering-graphql handoff, 1): Rails log captured (`/scratch/wave16-leftovers/assignments-tail/rb7.log`): sync save, destroy, a re-save of the deleted row (version 5), the override batch on it (old override deleted with `assignment_version` 5, new one created, versions), the topic's own overrides, inline score recompute, and a payload that then lists overrides. `plan_graded_remove` accepts only an empty batch; not ported.
- date_details narrow fallbacks (no cp15 requests): checkpointed parent `only_visible_to_overrides` change, Course override with omitted keys.

## Cost
Ruby covered: assignments row. Rust +2008/-77 in `crates/` over 6 commits (+15/-4 more in the JSON one), plus fixtures. No new dependencies. Slowed by saturated build slots (load ~50): 30-60 minute release builds, two killed at the 30-minute background limit, and one negative-control build that reused the shared target dir's binary.
