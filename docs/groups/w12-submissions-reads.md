# Wave 12: submissions-reads (slot 6)

Start 2026-11-27 15:30 UTC (base `3b3029f95fe`), end 2026-11-28 (see the last commit). Ruby covered (`route-groups.md`): submissions 9050, speedgrader 2273, gradebook (read parts) 5848.
Moved 85 cp11 requests in 18 commits. All on `rust-port` (`git merge-base --is-ancestor` checked).

## Commits (cp11 requests moved)
| Commit | Target | Moved |
|---|---|---:|
| `0deab3b0620` | shared: `AssignmentRows` quiz submission version + tool lookups (backwards-compatible, `assignment.rs`) | - |
| `64b37c79a54` | quiz `submission_history` 8, legacy `turnitin_data` 7, quiz `preview_url` version 6, `peer_review_submissions` 5 | 26 |
| `81b3e21eaca` | `speed_grader.json` legacy `turnitin_data` | 6 |
| `346224af21d` | speed_grader page/json with overrides 8, `submissions_api#show` unsaved row 4 (+ version `cached_due_date`, `Submission::Tardiness`, decimal `points_deducted` fixes) | 12 |
| `f8b9782f9b2` | speed_grader `proxy_submitter` 2, grading periods 2+2 | 6 |
| `913fc4ac3f6` | `submissions#show` checkpoints parent (`CHECKPOINT_SUBMISSIONS`, checkpoint `mark_read`) | 6 |
| `b3c40a0b6ea` | speed_grader originality reports 4, grouped index/summary representatives 3 (+ upload `word_count`) | 7 |
| `0a616b20081` | previews `flash.now` notice (+ deleted root submission is unsaved) | 4 |
| `80a49812bda` | speed_grader group grading 2, SIS `student_ids` 3, `include[]=provisional_grades` 2 (+ `HAS_GROUPS`, derived `sortable_name`) | 7 |
| `53d7c634ff9` | `for_students` `grading_period_id` | 1 |
| `5a75fb689d0` | `submissions#show` unsaved submission | 2 |
| `d512cea5dda` | `submissions#show` restricted quantitative data (teachers were shown unrestricted) | 1 |
| `bcf72540074` | `submissions#show` mobile embed 1, unauthorized pages via `render_course_unauthorized` | 1 |
| `c1395f6e77f` | `include[]=webhook_info` | 1 |
| `f5df7c7d43a` | nested `peer_review_submission` | 2 |
| `6241debf1db` | group-topic `discussion_entries` | 1 |
| `ab5a286a646` | `vericite_data` for graders | 1 |
| `b056947e4ec` | speed_grader page for differentiated assignments (due date line) | 1 |

## Gates
- Gate 1 (scripts in `rust/scripts/submissions-reads/w12/`, Rails vs Rust on the same state, `X-Canvas-Test-Pseudonym`): qhist 9/9, tii 43/43, prs 38/38 (4 both-500 differ only in `error_report_id`), sgtii 4/4, sgov 36/36 (with a no-override control and DA), nosub 14/14, sggp 9/9, cpshow 6/6 (incl. `mark_read` rows), sgorig 4/4, reps 12/12, pvflash 4/4, sggg 6/6 (`context.enrollments` sorted: Rails' `all_accepted_student_enrollments` has no ORDER BY), sisids 8/8, pgapi 13/13, gpfs 8/8, unsaved 4/4, rqd 15/15, embed 15/15, unauth 3/3, gde 6/6. `table_tests` run by the commit guard.
- Gate 2 (Rust mode, check-suite ids): submissions_api 403/403, quiz_submissions_api 46/46, speedgrader_spec 65/65, speedgrader_teacher_submission 22/22, speedgrader_teacher 22/22, speedgrader_quiz_submissions 6/6, speedgrader_mgp 2/2, speedgrader_student_group_filter 8/8, gradebook_turnitin 4/4, da_assignments 21/21, assignments_submissions_student 36/36, assignments_submissions_teacher 7/7, assignments_submissions_teacher_groups 5/5, assignments_anonymous_moderated 4/4, graded_discussion_nav_buttons 6/6. Two infra failures re-run green: speedgrader_spec 61 "no such frame" (dead Chrome, restarted `canvas-selenium-6`), one flaky `mediaCommentThumbnail` JS error (green in rust and external on re-run).
- Gate 3: every ported reason at 0 fallbacks in the spec runs; remaining fallbacks listed below.
- Gate 4: `current_originality_data` attempt forced to 999: `http_diff_sgtii` 0/4; the 22 specs did not notice (none checks the report URL's attempt). Reverted.

## Left (real blockers)
- `submissions/previews#show canvadocs` (2): the Canvadocs service.
- `submissions#show course unauthorized` (2): an invited teacher gets `check_for_readonly_enrollment_state`'s invitation notice, which page-shell (slot 3) hasn't ported; other unauthorized cases are served.
- `rubric_assessments#create peer_review_sub_assignment` (2): `PeerReview::SubmissionCreatorService` is `submit_homework` on the peer review sub assignment (submission writes, slot 5).
- `provisional_grades#publish rubric outcome tracking` (1): LearningOutcomeResult writes (outcomes, slot 13).
- `submissions#show plagiarism` (1): the anonymous peer-review view calls `vericite_data(lookup_data: true)`, which with the VeriCite plugin rechecks scores against the VeriCite service.
- `api_find with a non-numeric id` (shared `api/`, slot 3); `submission media_comment` (slot 5 per wave12.md).

## Left (portable, not done)
- `speed_grader.json assignment overrides` (1): differentiated assignments need `students_with_visibility` (the AssignmentVisibility rules) for `active_course_sections`, plus `visible_students_for_speed_grader`'s memoization, which reuses the `ignore_student_visibility` list when the gradebook includes are exactly `[:inactive]`. The student list itself is just `assigned_students` (active submission rows). Analysis and gate scripts (`setup_sgov.rb` DA cases) are ready.
