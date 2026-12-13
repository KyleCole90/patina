# Wave 24: grading

Area: `routes/submissions*`, `gradebook*`, `grading_config*`,
`grading_content*`, `modules*`, `outcomes_rubrics*`.

`Fallback(` sites in the area: 27 at dbbdce41e99, 21 after this wave.
At cp23 the area had 0 proxied requests in and out of the check suite.

## Changes

| SHA | Change | Sites |
|---|---|---|
| 0097a350786 | Module tool items render every display type (`in_rce`, `borderless`, `full_width*`, `in_nav_context`, default) through a `TagFrame` on LTI tag launches | 1 |
| 9e7853f61ff | `criteria_via_llm` rubric creates: the shell rubric, then Rails' Cedar 500 page. The association destroy route and quiz delete share `AssociationDestroy::plan/apply`; a destroy that leaves the rubric unused deletes it | 1 |
| f6d6680977a | Eportfolio URL submission preview without a screenshot: Rust renders Rails' template 500 page with the portfolio js_env | 1 |
| 85729e85ad7 | Legacy rubric pages in non-English locales: Rails' keys for the points, threshold, total, out-of and comment labels | 2 |
| 757f40dc3e1 | pv5 page view query, poll and results (`grading_content/pv5.rs`), with CanvasHttp's private-IP block (`canvas_http::request_checked`) and Net::HTTP's gzip inflate (`canvas_core::inflate`) | 1 |

## Gates

- Gate 1 (`rust/scripts/w24-grading`, slot 7): tool_items 30/30,
  llm 20/20, portfolio 3/3, legacy_fr 8/8, pv5 63/63.
  - pv5 runs with `PV5=1`: a pv5.yml mounted only into the slot's
    containers and a fake pv5 service container (`pv5-fake-7`, `pv5_fake.py`
    beside the gate scripts). The fake host is a private IP, so query and
    poll compare on the `InsecureUriError` path; results go through
    Net::HTTP and compare every status and header case.
  - rubric_destroy 3/4. The teacher route differs from Rails in
    Cache-Control/Pragma, a submissions `updated_at` touch and one
    version yaml. HEAD's route already did this work in Rust with the
    same diffs; this wave only moved it into `apply`.
- Gate 2 (rust mode): 9 check-suite files (module tools, assignment
  external tools, rubrics teacher/assignments/admin/API, eportfolios),
  181 examples, 0 failures.
- Gate 4: a mutant that keeps the framed layout for `borderless` tool
  items and rewords the pv5 "Result format is invalid" error was caught:
  tool_items 26/30, pv5 61/63.
- Write safety: no new warnings.

## Left (21)

- `gradebook/update_submission.rs` x5 and `submissions/updates.rs:245`:
  `GradeError::Fallback` passthroughs. The reasons come from
  `notify_store::plan_full` (notifications owner) and the submit
  precheck's asset processor (LTI owner).
- `submissions/updates.rs:2669` LTI asset processor notification: LTI
  owner; `lti/resubmit.rs` has the logic but it is `pub(super)`.
- `modules/duplicate_content.rs:170`: reasons from
  `assignments_store::duplicate_unsupported_except_rubric`
  (assignments owner).
- `modules/progression.rs:206` publish_final_grade: needs
  `Course#publish_final_grades`, shared with courses' publish_to_sis
  fallback (courses owner).
- `outcomes_rubrics/rubrics_writes.rs` x2: quiz delete when the rubric
  changes the assignment's points or replaces another grading
  association. Rails folds that into the assignment's own destroy save
  (one version, no submission touch), which `quizzes/common.rs` doesn't
  model (quizzes owner).
- External services, not reachable in test: Turnitin x2
  (`support_helpers.rs`), VeriCite, AcademicBenchmark x2, the outcomes
  service x2 and external new quiz alignments x2.
- `submissions/comments_pdf.rs:605`: non-WinAnsi TTF subsetting needs
  Prawn byte parity.
