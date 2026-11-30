# Wave 15: assignments-writes (slot 3)

2026-11-30 21:05 to 23:45 UTC. cp14 requests moved: 4 (2 annotatable creates, 1 graded anonymous topic create, 1 graded topic group override).

## Commits (cp14 requests)
- `9f830d7dc0d` (1, shared discussions `topics.rs`): `assignment complex param always_complex`. A graded anonymous topic create answers Rails' "Anonymous discussions cannot be graded" 400 (`set_assignment` other than `false`/`"false"`/`"0"`) instead of falling back on the assignment's `turnitin_settings`.
- `f66c38f7225` (3):
  - `assignment complex param annotatable_attachment_id` (2): API create copies the file into the course's hidden "Student Annotation Documents" folder (`copy_to_folder!`: ClonedItem, CC migration key, root-linked row, usage-rights lock, duplicate rename, course touch). Missing, unreadable, media and grouped cases still fall back. So do the Canvadocs-enabled ones.
  - `sync_overrides validation error` (1): override validation uses `effective_group_category_id` (assignment's, else the topic's new set). `UpdateCaller::Topic` gains `group_category`, which the graphql plan passes in (shared, graphql `ops_w12_writes.rs` and `ops_wave10.rs`, signature threaded, one line each).
  - A set override's destroy-save version now leads with `title` (`set_title_if_needed`). Found by gate 1, not on a check-suite path.

## Gates (t5 = HEAD `3a71cbbd927` + mine; table_tests ok)
- Gate 1 (`rust/scripts/assignments/w15/`): anon_graded 10/10. annotatable 11/11 with DB STATE_OK (copies, folder, locks, cloned items, versions). grp_ov (graphql twins) 4/4 with DB 0 diffs. Masks are new-row ids only.
- Gate 2, same counts in both modes: discussion_topics_api 248/1 (`:4148` mobile overrides, fails in both). discussions_edit_page 70/0. assignments_spec 122/3 (`:1415`, `:1318`, `:1326` fail in both).
- Gate 3: discussions run 1405 `served="rust"`, assignments run 2662. Neither run had a proxied request with a reason fixed here.
- Gate 4: with the error text broken (`gradeX`), anon_graded was 6/10. discussion_topics_api still passed, because the spec checks only the 400 status.

## Blockers (stay fallbacks)
- Checkpoints (`DiscussionCheckpointUpdaterService`): learning_object_dates (5), calendar destroy of a checkpointed topic (1), the `test_mode sync SLM edge case` (1, the edit page's ADHOC checkpoint example), convert_tag_overrides (1), complex existing (1, checkpointed topic).
- LTI 1.3 resource links / line items (3), and peer-review sub-assignment cleanup when switching to an external tool (2).
- Moderated grading enable (1): `update_cached_due_dates?` runs SLM with moderation audit events (`module_slm_blockers` leaves that to Rails).
- Linked-submittable saves (3, quiz/topic `update_submittable`), online_quiz create (1, classic quiz build), page Mastery Paths noop (3, WikiPage save), non-UTC create (1, no tz crate).
- Nondeterministic: `assign_peer_reviews` (rand), preloaded student_ids order. Override relock (1): write-then-fallback risk.

## Found, not mine (for audit / discussions)
- REST graded topic create with HTML `message`: writes the topic and assignment, then falls back on `api_user_content`, so Rails creates a second pair (write-then-fallback).

## Cost
Ruby covered: assignments row (see route-groups.md). Rust: +276/-15 `.rs` over 2 commits, plus parity scripts. Shared: topics.rs, graphql plan files. No new dependencies. Release builds took 15-25 min each (6 of them). The cp14 example-to-request mapping by timestamp first pointed at the wrong edit-page example.
