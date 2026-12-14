# Wave 24: assignments, round 2

Area: `rust/crates/web/src/routes/assignments*`.

## Counts

- `Fallback(` in the area: 126 before (99d5631260f; round 1's
  report said 127), 120 after. 6 sites removed.
- Proxied: 0 in and out of the check suite before (cp23) and
  after. On the new gate 1 cases, only `api destroy points`
  proxies, by design (see Left).

## Changed

### df6c096d4ef: destroy cascades

`Assignment#destroy` fell back for any module item, rubric
association, linked topic or quiz with module items, and, outside
test mode, for any graded topic. The new
`routes/assignments/destroy.rs` ports:
- `ContentTag.delete_for`
- the grading RubricAssociation's soft delete: the association
  count, outcome alignments, and destroying an unused rubric
- the topic and quiz destroys, each with its own tags
- the production stream-item job

Gate 1 also fixed four old diffs on these paths:
- the quiz version's key order
- the sub-assignment and `has_sub_assignments` version leads
- score statistics, now computed after the recompute because it
  runs after commit
- the web destroy's `cache_buster` headers and HTML 404

### Regrades of graded submissions

An update that changed points, grading type or grading standard
fell back whenever a submission was graded. This now runs
`update_student_submissions`. Each graded submission:
- gets its grade recomputed from its score (pass/fail
  `complete` gets the new points)
- gets `graded_at` and grader set
- gets an explicit version
- gets an audit row against the old `points_possible`

The course recompute runs after the loop. Rails runs all of this
inside the assignment save, so:
- the statistics read sees the scores from before the request;
- the later lifecycle recompute skips its grade pass.

Production queues the job instead.

`assignment_changed_not_sub` is modeled in
`db/src/submissions_grading.rs` (`SaveOpts::assignment_changed`)
and `db/src/submission_callbacks.rs` (`skip_update_assignment`).
It skips `update_final_score` and the context-module job, and the
audit row takes the old points.

### Shared-file edits

Each one is minimal:
- `routes/quizzes/common.rs`: `QuizTagsDestroy` is now
  `pub(crate)` and has `is_empty`.
- `db/src/submissions_grading.rs`: `regrade_for_assignment_change`,
  `resave_regraded_submission`, and the `points_possible_before`
  audit parameter.
- `db/src/submission_callbacks.rs`: the `skip_update_assignment`
  flag.

## Gates

- Gate 1, `rust/scripts/w24-assignments2/run.sh`:
  - `destroys`: 14/15. The 15th is a known diff, listed under
    Left.
  - `regrades`: 7/7 (points, percent, pass/fail and letter
    grades; type changes; a student 403).
- Gate 2, both modes:
  - Destroy batch: 10 files (assignments, quizzes API, topics
    API, announcements, calendar x3, discussions index, groups,
    dashboard). No Rust-only failures once calendar2_month:595
    was fixed (a SubAssignment points lookup). The failures
    that fail in both modes: assignments_spec 1318, 1326,
    1415; quizzes_api 236, 261, 297, 694; discussion_topics_api
    4148; calendar2_month 619.
  - Regrade batch: check-suite examples of
    assignments_grading_type, assignment_edit,
    assignments_group, omit_from_final_grade and
    assignments_spec. 204 examples, 0 failures in both modes.
- Gate 4:
  - Destroy: dropping `updated_at` from the rubric lead turns
    3 rubric cases into DIFF.
  - Regrade: dropping `workflow_state` from the regrade lead
    leaves 1/7 identical.

## Left (120 sites)

Mine, still to do:
- `api destroy points`: a grading rubric whose points differ
  from the assignment's. `touch_association` reorders the
  save's version, which is not modeled. This path also covers
  duplicate grading associations and the LTI
  `destroy_unlinked` rubric path.
- Web DELETE of a sub-assignment id returns a 404 whose page
  env lacks `IN_PACED_COURSE` and `DIRECT_SHARE_ENABLED`. Rails
  renders the course-context 404, and this needs
  `not_found_in_context` with a page shell.
- Update/create:
  - broadcast notifications (create, and update with
    overrides)
  - closed grading periods
  - date ordering validation
  - non-simple submission types
  - the linked quiz/topic sync in `submittable.rs`
  - topic peer-review sub-assignments
- `checkpoint_dates.rs`: notifications and creating a
  checkpoint.
- `duplicate.rs`: duplicating sub-assignments.
- Show-page pieces (`pages.rs`, `tool_page.rs`): the student
  view and the rubric in a locale, plagiarism, annotation and
  asset processors, and the quiz_lti and external_tool pieces.

Other owners, unchanged from round 1:
- Horizon courses fall back in `CourseShell::load` (page shell).
- LTI2 `tool_settings_tool` lookups (lti).
- `sync_overrides` validation fallbacks (discussions, graphql),
  in `date_details.rs` and `overrides.rs`.
