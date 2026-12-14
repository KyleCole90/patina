# Wave 25: assignments

Area: `rust/crates/web/src/routes/assignments*` (slot 6).

## Counts

- `Fallback(` in the area: 124 at c920e64973f, 111 after.
  13 sites removed (one narrowed: the classic student view in
  a locale now proxies only its locked page).
- Proxied: cp24 had 0 in the check suite and 4 outside it, none
  in this area. Gate 2 below: 0 proxied. Gate 1: only the
  intended `classic fr fr_locked` case proxies.

## Changed

Commits:
- 7a06c333235: shared page and LTI fixes
- 2637a4f0c8f: the area

- Destroy with a grading rubric whose points differ from the
  assignment's (`destroy.rs`, `api_crud.rs`): Rails' rubric
  association destroy re-saves the deleted assignment with the
  rubric's points. That save regrades graded submissions,
  re-saves every submission (`update_submissions_later`), and
  recomputes scores inside its transaction, so score statistics
  keep their pre-request values. Duplicate grading associations
  are destroyed like `assert_uniqueness` does
  (`rubrics_writes::replace_other_grading_associations`, now
  `pub(crate)`).
- `mark_course_progressions_outdated` bumps `lock_version`
  (optimistic locking on `update_all`). This is shared with lti
  `ags_writes`, which models the same Rails method.
- The web destroy's JSON gets `cache_buster` headers for
  non-XHR requests.
- Show page:
  - The A2 view and the classic student view serve every locale.
    The classic view's templates (`show_student.html`,
    `submission_sidebar.html`), available dates, durations,
    grades, the VDD tooltip and the crumb go through the
    catalogue.
  - A locked classic page in a locale still proxies:
    `lock_explanation` lives in canvas-serializers, which has no
    catalogue.
  - `rubric_full.html` goes through the catalogue, with `I18n.n`
    numbers, so the teacher's active rubric serves in a locale.
  - Show enqueues `Submission#context_module_action` (plain
    `delay`) for the viewer's own submission, as Rails does. The
    classic view was missing it.
  - Tool page: the attempts rows, the teacher-as-student
    overview, homework tools on the teacher page, and dropped
    tool rows. A locked tool assignment renders the classic page.
  - Peer reviews with differentiated visibility.
  - a11y targets.
- Shared, minimal edits:
  - `page/layout.rs`: Oj's round-off check. A 16-digit print of
    17+ characters ending in 0001/9999 falls back to
    `Float#to_s`; before this, every page ENV printed 0.94 as
    0.9399999999999999.
  - `lti/launches.rs`: the space before the launch wrapper's `>`.

## Gates

- Gate 1 (`rust/scripts/w25-assignments/run.sh`):
  - destroys: 9/9 identical with full DB rows, including
    logged-out and outsider cases.
  - pages: 26/33. The other 7 are tool pages that differ only
    by the random `oauth_nonce`; Rails differs from itself
    there.
- Gate 2, both modes, on 10 assignment selenium specs (364
  examples). The Rust failures match Rails':
  - assignments_spec 1318 and 1326
  - submissions_student 155, 187, 197
  - external_tool 179

  `assignments_spec:1415` failed once in Rust mode. Rerun alone,
  it fails in Rails mode too.

  The Rust server proxied nothing during the run.
- Gate 4 (`gate4.sh`): the mutant skips the folded save's
  points write in `destroy.rs`. Gate 1 destroys then gave 5/9:
  the three points-fold API cases and the web destroy differ in
  assignment, version and score rows. The reverted tree gave 9/9.

## Left (111)

- Notifications (slot 11 owns these): broadcast notifications
  on create and update, checkpoints created, and the LOD
  notification sites.
- LTI (slot 14 owns these):
  - plagiarism and asset processors
  - quiz_lti (tool page, new, edit, web create)
  - the A2 external tool view
  - the tool page in a locale (the launch is English-only)
  - 1.3 resource links
- Still in this area:
  - the teacher locked view
  - the tool page with an active or enhanced rubric (the rubric
    JS env on the tool path), and its submission sidebar
  - linked quiz/topic sync on update
  - date validation and closed grading periods on update
  - duplicating sub-assignments
  - `parse_id` (71 callers)
  - the api_crud complex params
