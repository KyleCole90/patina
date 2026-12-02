# Wave 16: assignments-tail2 (slot 6)

Items completed: all 4 (2 cp15 GraphQL `UpdateDiscussionTopic` requests, 2 `date_details` checkpoint fallbacks, 14 unregistered `assignments`/`assignments_api` routes; 2 undefined `assignments#update` routes dropped).

## Commits
- `5b1571df3f4` (shared): `crates/db/src/modules_rows.rs` — additive `recompute_slm_with_checkpoints` and `slm_blockers_with_checkpoints` for `create_sub_assignment_submissions`.
- `11be1746f36`: checkpoint SLM recompute in `UpdateDiscussionTopic` (line 1628), graded→ungraded with `assignmentOverrides` + `ungradedDiscussionOverrides` (line 395), `date_details` parent `only_visible_to_overrides` + Course/everyone partial date keys, active filter on `assignment_submission_ids`, and `w16tail2/{slm_cp,udt_ungrade,lod_cp_edge}` parity suites.
- `25a6805b633` (shared): `routes/lti.rs`, `routes/lti/launches.rs` — additive `assignment_launch_borderless` helper (`lti/unframed_launch` for `display=borderless`).
- `fd5a378ce61`: 14 unregistered routes (13 `no` + 1 shadowed `bulk_update` `param`): `assignments_api#{user_index,student_group_members,duplicate,retry_alignment_clone,bulk_update,accessibility_scan,accessibility_queue_scan}` and `assignments#{index,show,rubric_data,assign_peer_review,tool_launch,publish_quizzes,unpublish_quizzes}`, plus 5 Gate 1 suites (`unreg_*`).

## Gates (`table_tests` ok; 5 release builds `b1`–`b5`)
- Gate 1 (`rust/scripts/assignments/w16tail2/` + `w16/cp_lod`): `slm_cp` 4/4, `udt_ungrade` 3/3, `lod_cp_edge` 10/10, `w16/cp_lod` 22/22, `unreg_api_reads` 19/19, `unreg_api_writes` 12/12, `unreg_a11y` 11/11, `unreg_web` 17/17, `unreg_web_html` 10/10 — all 108/108 identical, 0 DB diffs (`STATE_OK`). Every unregistered route tested with refused user and logged-out request. Masks: twin/random IDs, volatile URLs/timestamps, and per-user ENV tokens on HTML error/LTI pages.
- Gate 2 (`both-modes.sh`, slot 6, rust vs external): `discussions_edit_page_spec` 70/0 (398s vs 442s); `discussion_topic_show_spec` 41/4 AI-only both (128s vs 167s); `assignments_show_assign_to_spec` 26/0 (267s vs 263s).
- Gate 3: Selenium rust logs — `discussions_edit_page_spec` 1087 rust / 1 unrelated proxy (`topic state: unpublished`, `UpdateDiscussionTopic` 33/34 rust incl. lines 1628 & 395); `discussion_topic_show_spec` 351/351 rust (`PUT date_details` 2/2); `assignments_show_assign_to_spec` 233/233 rust (`PUT date_details` 4/4). Item 4 suites: 65 `served="rust"`, 4 intentional format/HTML-404 fallbacks.
- Gate 4: broke `apply_ungraded_overrides` on separate target dir `-neg` → `discussions_edit_page_spec.rb:395` failed 1/1 with `UpdateDiscussionTopic` `served="rust"`.

## Left / Dropped
- `PATCH`/`PUT /courses/:course_id/assignments/:id` (`assignments#update`): dropped — `AssignmentsController.action_methods.include?("update")` is `false` in Rails.
- Narrow pre-write fallbacks remain for non-UTC/blueprint/grading-period/linked-submittable writes, `duplicate` retry targets / New Quiz `result_type`, `rubric_data` HTML 404, and non-HTML `tool_launch` format requests.
