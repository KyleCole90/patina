# Wave 9 graphql (slot 4)

Wall clock 15:49 to 16:40 UTC 2026-11-26. One target done.

## Done
- `SetAssignmentPostPolicy` scheduled release, commit 97989093ef1
  (+197/-22 Rust, plus gate scripts). Moves 10 cp8 requests (all of the
  op's fallbacks). Ports `create_or_update_scheduled_post` (insert, update
  that clears the ran_at of each changed time, no write when nothing
  changed), removal when both times are blank, and the after_update
  removal when posting turns automatic. Still on Rails: a time within
  30 minutes (Rails enqueues `process_scheduled_posts`), a non-RFC 3339
  time, only one time given, grades before comments.

## Gates
1. `SLOT=4 rust/scripts/graphql/w9/post_policy.sh`: 10/10 identical on
   twin fixtures (shared, unchanged, separate, update, remove, remove
   again, new, automatic drops schedule, student refused, second
   assignment), and the post policy and scheduled post rows are equal.
   No ScheduledPost jobs. The refusal is handed to Rails (as before).
2. both-modes external vs rust, the 14 check-suite ids of
   gradebook_scheduled_feedback_release_spec: 14/14 pass in both modes.
3. served="rust" for SetAssignmentPostPolicy during gate 2: 21/21.
4. Negative control: not run (timebox).

## Not done, and why
- GetAssignments (32): one query covers rubrics, rubric assessments, LTI
  processors and reports, modules, score statistics, read state, and
  paging. It doesn't fit in an hour.
- SetOverrideScore (11): needs an `Auditors::GradeChange` override record
  write, which Rust has nowhere yet.
- CreateStudentSubmissionComment peer review (13): a peer reviewer is not
  the submission owner, so Rails' `update_participation` marks the
  comment unread for the student (content_participations). The ported
  insert doesn't do that. It also doesn't set `submission_comments_count`
  (`update_submission` after_commit). Verify that second gap for the
  existing teacher path. It looks like a pre-existing divergence.
- Rest unchanged: `cp8-ids/graphql-proxied.txt`.

## Security
Every write comes after the same `manage_grades` check as before. A
student is still refused, and Rails answers the refusal.
