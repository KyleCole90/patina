# w16 grading-a

Slot 13. 2026-12-03 ~17:20 to ~21:00 UTC. Log: /scratch/wave16-leftovers/grading-a/LOG.md.

**Fallback( sites in routes/submissions, routes/gradebook, routes/speedgrader (+ their .rs)
and db/src/submissions_grading.rs: 560 before (c5f1a63fe3e), 540 after.**

## What changed
- `8fe17d1af34` comment that posts a submission (`post_submission_for_comment`, all three
  comment paths): `update!(posted_at:)`'s `on_update_send_to_streams` regenerates the stream
  item (Rails' attribute order: `assignment_id`, `group_id` first) and `touch_user`.
  `course_score_statistics`: Rails runs `post_submissions` inside the save's transaction and
  `update_score_statistics` reads on the secondary connection, so it sees the scores from
  before the request. Rust computes the statistics first and skips them in the recompute
  (new `RecomputeOptions::score_statistics`, default true). The module-progression2 report
  had this backwards: Rails writes no new statistics there, and Rust wrote fresh ones.
- `3a30ea8dc64` gradebook pages (show, history, grade_summary index/show, gradebook_upload new/show,
  submissions_upload, speed_grader): `require_user` first (`login_redirect::serve_user`; no
  gradebook action skips it), then `courses::page_course_id` (Rails' 404 page, active tab nil).
  8 "invalid course_id" sites are gone. 13 flag/policy-eval sites use `api::raised::db_err`.
  No shared code changed (an early `pub(crate) mod raised` was dropped when 887fb607c24 landed).

## Gates
- Gate 1, slot 13:
  - `scripts/grading-a/run.sh gb404`: 116/118. The 2 diffs are valid `/grades` cases that are the
    same before this change: header whitespace, and `no-store` vs `no-cache` on the teacher redirect.
  - `module-progression/common.sh mp2`: 10/14 (9 before). The teacher comment case is SAME.
    The 4 quiz diffs are the known YAML-order ones.
- Gate 2, check-suite ids, external and rust, 0 failures in both modes: submissions_api 403,
  submission_comments_api 23, gradebook 54, gradebook_uploads 28, gradebook_history 5,
  speedgrader 65, student_grades_page 18, grades 12.
- Gate 4 (/scratch/cargo/grading-a-neg, statistics left in the recompute): mp2 falls to 9/14,
  and the comment case differs on `course_score_statistics`.
- write-safety check.py: 0.

## Left, and why
- 540 sites. Almost all are one-off reasons, such as YAML decoding, plagiarism/vericite,
  moderation, rubric data, late policy params and submissions#show variants. Each needs its own
  port and gate, which this run didn't reach.
- The submissions#show/previews/downloads "missing X" 404s happen after `require_context`, so
  they need the 404 page in the course layout (like quizzes' `quiz_not_found`), not
  `not_found_page`.
- Gate setup notes: slot 13's DB had two Site Admin accounts after a cold start, which made
  every token invalid. Running the courses-a seed resets sequences, and mp2's id namer then
  needs distinct sequence ranges.
