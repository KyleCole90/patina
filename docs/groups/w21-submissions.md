# Wave 21: submissions (slot 7)

Area: `rust/crates/web/src/routes/submissions*`, `routes/speedgrader*`,
and `routes/gradebook*` (plus shared DB/notification helpers in
`rust/crates/db/src/{submissions_rows,submissions_grading,speedgrader_rows,gradebook_rows,rubric_assessments_extra}.rs`
and `rust/crates/web/src/notifications.rs`).

## Summary Counts

| Metric | Before (`be5a2440620`) | On `rust-port` (`2e64355850e`) | After queued Commit C (`req.1796952045337369303.h7Ah`) | Delta |
|---|---:|---:|---:|---:|
| Unregistered routes (`route-coverage.tsv`) | 3 | 0 | 0 | -3 |
| `cp20-rust` proxied hits in area | 0 | 0 | 0 | 0 |
| `cp20-proxied` hits in area | 0 | 0 | 0 | 0 |
| `Fallback(` lines in `routes/submissions*` | 194 | 61 | 6 | -188 |
| `Fallback(` lines in `routes/speedgrader*` | 57 | 0 | 0 | -57 |
| `Fallback(` lines in `routes/gradebook*` | 122 | 95 | 5 *(4 arms)* | -117 |
| **Total `Fallback(` lines in area** | **373** | **156** | **11 *(10 sites)*** | **-362 (-97.1%)** |

Unregistered routes closed (`3 -> 0`):
- `PUT /api/v1/submissions/:id/what_if_grades` (`what_if_grades_api#update`)
- `PUT /api/v1/courses/:course_id/what_if_grades/reset` (`what_if_grades_api#reset_for_student_course`)
- `POST /submissions/:submission_id/docviewer_audit_events` (`docviewer_audit_events#create`)
*(Note: `quizzes/quiz_submission_questions#show` belongs to `quizzes` (slot 11) and `support_helpers/asset_processor#submission_details` belongs to `rubrics-misc` (slot 18).)*

## Changed

Commits landed and confirmed on `rust-port`:

1. **`46a2493e3ed`** — `submissions: port what-if grades and docviewer audit events`
   - Registered and ported `what_if_grades_api#update`, `what_if_grades_api#reset_for_student_course` (including `GradeCalculator` what-if mode and BigDecimal `compute_scores` JSON), and `docviewer_audit_events#create` (Canvadoc JWT decode/validation + audit event insert), plus the `rust/scripts/w21-submissions/` Gate 1 harness.
2. **`ba27566707a`** — `submissions: port plagiarism, orphan comments, zip sender`
   - Ported Turnitin/VeriCite report & resubmit data shapes, submission comments without an existing submission row (orphan comments), and the `content_zipper_process_attachment` zip sender in test mode.
3. **`090c8342aa0`** — `submissions: send grade and peer review notifications`
   - Ported `Submission Graded` / `Submission Grade Changed` and peer review notification rendering and delivery from Rust `grade_student` callers.
4. **`6529174bf98`** — `db: add effective_grading_standard for ops_reads`
   - Hotfix adding `canvas_db::graphql_w12_writes::effective_grading_standard` referenced by `ops_reads.rs:1380` on `rust-port`.
5. **`ecb7b677ec9`** — `submissions: port Wave E1 fallbacks and Turnitin MD5`
   - Ported remaining fallbacks in `audit_and_aliases`, `checkpoints`, `read_state`, `pending` (comment/message/group/discussion intents), `files_and_comments` (zip download, auditable/HTML comment updates), `plagiarism` (legacy Turnitin signed MD5 URL), `support_helpers` (`ServiceAppender` + `CourseFixer` late-policy applicator), `comments_pdf` (multi-page wrapped WinAnsi PDF with HTML-to-text), `late_policy_applicator_for_course`, and `send_submission_comment_notifications`.
6. **`2e64355850e`** — `speedgrader: port overrides, moderation, show, summary`
   - Eliminated all remaining SpeedGrader fallbacks (`57 -> 0`): assignment overrides visibility, student group filter, moderation & provisional grades, rubric assessments (group mirroring, `graded_anonymously`, outcome rollups, reminders, destroy), and HTML/JSON settings (`speed_grader.html`).
   - Ported remaining fallbacks in `submissions/{show,previews,canvadoc_links,peer_reviews,reads}` (including bookmarked pagination, GMT lock date formatting, `basic_lti_launch` / `student_annotation` previews, `downloads#show` error/auth paths) and `gradebook/grade_summary` (course nicknames, peer review sub-assignments, legacy rubric partial, attachments, Turnitin/originality, anonymous comment authors).

Queued in `/scratch/wt/commit-queue/req.1796952045337369303.h7Ah` (snapshotted, `ready`, awaiting next `commit-guard` batch; built & fully Gate 1/2 verified):

7. **`gradebook: port gradebook and submissions update fallbacks`** (11 files: `routes/gradebook.rs`, `routes/gradebook/{bulk_writes,custom_columns,data_endpoints,history_api,pages,rubrics,submissions_zip,update_submission,uploads}.rs`, `routes/submissions/updates.rs`)
   - Ported remaining fallbacks across gradebook endpoints and `submissions/updates` (non-UTC gradebook history, custom column shapes, rubric pagination, anonymous submissions upload presenter, `update_submission` HTML/comments/provisional/graded_anonymously, `submissions#create` web validation redirects, `submissions#update` group/HTML/provisional/comment notifications).

## Gates

All gates ran on slot 7 against the incremental `--profile gate` musl binary (`CARGO_TARGET_DIR=/scratch/cargo/w21-submissions`), built cleanly with 0 errors and 0 warnings across all 41 modified owned files.

- **Write safety** (`python3 rust/scripts/write-safety/check.py`): `0 fallback(s) after a write` before every commit.
- **Gate 1** (`rust/scripts/w21-submissions/run.sh`, `rust/scripts/w20-submissions/run.sh`, slot 7):
  - Waves A-D (12 sets, 161/161 cases identical `(rust)` on Wave E final binary): `what_if` 32/32, `docviewer` 21/21, `notify_send` 8/8, `w20/notify` 15/15, `w20/gb` 27/27, `gb_brief` 4/4, `zip_sender` 2/2, `sg_overrides` 12/12, `orphan_comment` 16/16, `plagiarism_brief` 4/4, `sg_wave_c` 8/8, `gb_wave_d` 12/12.
  - Wave E (3 sets, 49 cases: `e1_wave` 18, `e2_wave` 15, `e3_wave` 16): 48/49 served `(rust)` (1 case proxied by shared `canvas_serializers` `"entered_grade score_to_grade with grading standard"`); all owned route behaviors verified identical to Rails (Turnitin MD5, Prawn WinAnsi wrapped PDF byte-for-byte, `read_state` 422/500, `update_submission` provisional/HTML/400, `rubric_assessments` group/anonymous, `web_comment` HTML).
- **Gate 2** (`rust/scripts/both-modes.sh` with `suite-args.sh`, slot 7):
  - Waves A-D baseline + extended sweep: **88 specs, 1,759 examples, 0 Rust-only regressions**.
  - Wave E final binary sweep: **31 specs, 884 examples, 0 Rust-only regressions** (`submissions_api_spec.rb` 403/403, `submission_comments_api_spec.rb` 23/23, `gradebooks_spec.rb` 11/11, `speedgrader_spec.rb` 65/65, `student_grades_late_policies_spec.rb` 4/4, plus 26 Selenium specs 378/378 covering submissions, SpeedGrader, gradebook, moderation, peer reviews, and student grades).
- **Gate 4** (`rust/scripts/gate4.sh` on `what_if`):
  - Mutant (`score = -999.0` in `what_if.rs`) failed 15/32 cases against Rails (`17 of 32 identical`, exit 1), proving the differential harness catches real divergence.

## What Is Left (and Why)

Once queued Commit C (`req.1796952045337369303.h7Ah`) lands, **0** unported route fallbacks remain in the area. The remaining 11 `Fallback(` grep lines (10 logical sites) across `routes/submissions*`, `routes/speedgrader*`, and `routes/gradebook*` are 5 genuine external HTTP / TrueType font-subsetting sites and 5 `GradeError::Fallback` pass-through arms from shared `canvas_db::submissions_grading`:

1. `rust/crates/web/src/routes/submissions/comments_pdf.rs:605` (`submission_comments#index non-winansi ttf font subsetting`): Prawn PDF rendering of non-WinAnsi Unicode characters (CJK/emoji/etc.) requires TrueType font subsetting (`NotoSans`/`DejaVuSans.ttf`). All WinAnsi (ASCII/Latin-1) comments render natively in Rust with Helvetica AFM widths, kerning, HTML-to-text, and multi-page wrapping.
2. `rust/crates/web/src/routes/submissions/show_vericite.rs:215` (`submissions#show vericite score lookup`): live outbound HTTP score lookup against external VeriCite API when score is uncached.
3. `rust/crates/web/src/routes/submissions/support_helpers.rs:113` (`support_helpers turnitin fix with broken objects`): site-admin-only `TurnitinSubmissionFixer` outbound Turnitin SOAP/HTTP repair job.
4. `rust/crates/web/src/routes/submissions/support_helpers.rs:137` (`support_helpers turnitin assignment fix`): site-admin-only `TurnitinAssignmentFixer` outbound Turnitin SOAP/HTTP repair job.
5. `rust/crates/web/src/routes/submissions/support_helpers.rs:150` (`support_helpers turnitin lti attachment fix`): site-admin-only `TurnitinLtiAttachmentFixer` outbound Turnitin LTI HTTP repair job.
6. `rust/crates/web/src/routes/submissions/updates.rs:245` (`GradeError::Fallback(r)`): error-propagation arm forwarding `canvas_db::submissions_grading::GradeError::Fallback` (shared grading engine edge cases: conditional release, module completion, observer alerts, quiz grading edge cases, Turnitin/asset-processor submission hooks).
7. `rust/crates/web/src/routes/gradebook/update_submission.rs:562-563, 604, 646, 873` (4 arms / 5 grep lines): error-propagation arms forwarding `canvas_db::submissions_grading::GradeError::Fallback`.
