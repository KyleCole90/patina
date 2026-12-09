# w20-submissions (slot 7)

Area: routes/submissions, routes/speedgrader, routes/gradebook, and the
grading notifications inside the shared `grade_student`.

## Changed (SHAs)
These five were queued through commit-paths at 20:15 EST on 2026-12-08, in this order. Look them up by subject on rust-port:
- `grading: shared pieces for the submissions area`
- `submissions: zip json, support helpers, not-found`
- `speedgrader: Rails' answers instead of fallbacks`
- `gradebook: non-hash params and page refusals`
- `scripts: w20-submissions gate 1 harness`

- **Unregistered routes now served:** `GET .../submissions.json` (zip=1
  builds or reuses `submissions.zip`, enqueues `ContentZipper`, touches the
  assignment; old zips are destroyed); 7 Turnitin, 2 plagiarism-platform and
  the submission-lifecycle support helpers (site admin, plain
  `Enqueued ...` text, Rails' JSON errors); submissions destroy/edit routes
  that have no action (404).
- **Fallbacks replaced by Rails' answers:**
  - SpeedGrader page/JSON: large roster, unpublished and blank assignment, missing
    assignment (404 page), `ensure_moderation_grader` shared.
  - Submission show and preview: user-not-found redirects with Rails' flash; preview's comes from
    `rescue_from`, so `no-cache`.
  - Gradebook: history, uploads and grade summary refusals and 404s; rubric assessment 404s and export 401 in
    their course.
  - `params.require(:x).permit` on a non-hash param: Rails' NoMethodError 500, through the new
    `Fallback::no_method_on`.
  - `update_submission`: no longer grades a `submissions[]` list that Rails rejects with 500.
  - 43 `parse_local_id` sites could no longer fail.
- **Grading notifications:** `grade_student` falls back only when a Submission
  broadcast can send: course available; graded or grade changed needs a
  posted grade on a published assignment. It grades in Rust for manually
  posted grades, unpublished assignments and unavailable courses.
- **Shared fixes that gate 1 found:**
  - Page shell `IS_LARGE_ROSTER`, via the new `course_large_roster` helper,
    also used by SpeedGrader.
  - `touch_context` covers Assignment contexts.
  - The grade's unread mark follows `participate_as_student`.
  - The submission version is written after the after_save chain, as Rails
    orders it.
  - Grade summary uses a hidden assignment's own post policy.

## Gates
- **Gate 1** (rust/scripts/w20-submissions, slot 7):
  - zip_json 19/19, noaction 24/24, sg 48/48, show 72/72, support 108/108, ra404 32/32, noasg 12/12,
    nonhash 123/123, notify 15/15 (`SEED=seed_notify.rb`).
  - gb 25/27: the grade summary page HTML differs (React placeholders). That
    template wasn't touched, and Rust served the route before this wave.
  - The 16 `update_submission` raises are proxied by the shared rule for a 500
    page in a context.
- **Gate 2:** passed in both modes on slot 7. submissions_api: external 17 failures, rust 16 (a subset). speedgrader 67/67, sg_teacher_submission 22/22, gradebook_uploads 28/28. assignments_submissions_teacher: external 2 failures, rust 1 (a subset). grades 12/12. No failures happen only in Rust.
- **Gate 4:** I mutated the zip check in files_and_comments.rs to `is_some_and(|z| !z.is_empty())`. The zip_json set caught it: `.json?zip=` gave 200 instead of 406, and gate 1 exited 1.
- write-safety check.py: 0.

## Counts
| | before | after |
|---|---|---|
| `Fallback(` routes/submissions | 197 | 188 |
| `Fallback(` routes/speedgrader | 65 | 57 |
| `Fallback(` routes/gradebook | 139 | 120 |
| `Fallback(` all crates | 6,899 | 6,864 |
| Proxied in my area (cp19) | 13 (12 submissions.json, 1 ra 404) | 0 (gate 1) |

## Left, and why
- **what_if_grades (2 routes):** needs the grade calculator's what-if mode and
  Rails' `compute_scores` JSON (BigDecimal strings).
- **docviewer_audit_events:** Canvadoc JWT secret and docviewer; no spec traffic.
- **Sending grade notifications in Rust (graded/grade changed when they do
  send):** render `submission_graded`/`_grade_changed` and plan them from the
  six `grade_student` callers. Rails still serves those grades.
- **Remaining `Fallback(` in the area:**
  - SpeedGrader override visibility.
  - Anonymous comment authors.
  - Comments without a submission.
  - Turnitin/VeriCite data shapes.
  - Complex `submissions#create`/`update` paths (provisional grades, rubric,
    media, LTI).
- **Grade summary page HTML** differs from Rails (see gate 1).
- The shared `content_zipper_process_attachment` helper records production's
  sender; the submissions route sets the test env's `Sender::Other`.
  eportfolios (groups) uses the helper unchanged.
