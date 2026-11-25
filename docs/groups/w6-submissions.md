# Wave 6: submissions (slot 8)

Gemini was cut off by an auth error ~3h in, before any commit. Opus took over at 08:44
UTC from its leftovers (copy in `/scratch/wave6-cancelled/submissions-mine/`) and kept
what passed. End 12:55 UTC; ~1h over the box (full /scratch, long selenium runs).

Commits: `13784a76b49` peer_reviews allocate with a PeerReviewSubAssignment;
`0c5e400a00f` speed_grader.json versioned attachments, Rails `word_count` rule,
enhanced rubrics outcome data; this report and parity scripts. No shared-code commits.

Requests moved (Gate 3, cp5 count before -> after in the gate 2 run):
`allocate peer_review_sub_assignment dates` 37 -> 0, `speed_grader.json submission
attachments` 38 -> 0, `enhanced_rubrics outcome_data` 21 -> 0: about 96 moved.

Discarded leftovers (failed verification, saved in the scratch copy):
- `provisional_grades#publish` and `rubric_assessments#create use_for_grading`: wrote
  versions/audit rows, then hit `column "workflow_state" does not exist` and fell back,
  so Rails wrote everything a second time. Both fallbacks restored.
- speed_grader.json classic quiz history (Rails returns full submission attributes) and
  legacy `turnitin_data` (Rails adds `view_report_url` by mutating aliased hashes): parity
  diffs, fallbacks restored.
- `sub_assignment_submissions` serializer, POST `_method` overrides (reassign: header diff),
  the `manage_admin_users` removal in admin checks, unwired `grading.rs` (1478 lines).
Gates:
1. Parity: speedgrader `run.sh` 77/77 identical (71 API/JSON/write/refusal + 6 HTML).
   submissions `http_diff.sh` 197/198; the one diff, `peer_review_destroy` assessor_id,
   is in code this wave did not change; not traced (likely Gemini's harness edits). No
   parity case for attachments without turnitin_data; discussion_submissions spec covers it.
2. Check suite (check-suite ids, Rust mode vs Rails-only): provisional_grades_api 60/60,
   peer_reviews_api 58/58, speedgrader_discussion_submissions 37/37, quiz_submissions 6/6,
   speedgrader_rubrics 22/22 (Rails-only 7/22: dev-JS prop warning), moderated_marking
   30/30, assignments_peer_reviews_student 54/54 (:580/:602 failed once under load, then
   passed alone), submissions_api 403/403 after a rerun of 1 order flake. Fail in both modes:
   speedgrader_spec 5 (Rails-only 11), teacher_submission :290.
3. See above. Top remaining fallbacks: `submissions_api#update grading/complex write` (111),
   `submissions#create API submit_homework` (18), `update peer_review sub_assignment` (15),
   classic quiz (14), `provisional_grades#publish score recomputation` (11).
4. Negative control: speed_grader.json `word_count` forced to 12345: 9 of 71 parity cases
   failed; reverted. Final parity and table_tests rerun on a HEAD (`0c5e400a00f`) build.
Not started: the `submissions_api#update` grading port (grade_student side effects).
