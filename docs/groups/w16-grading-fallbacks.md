# w16 grading-fallbacks

Slot 6, Opus. Start 2026-12-02T21:41Z, end 2026-12-03T01:45Z. Base `4a0fcc26d4b`.

## Inventory
At the base, 918 `Fallback(` sites (817 distinct reasons) mentioned grades, scores or submissions. Classified by reason in `/scratch/wave16-leftovers/grading-fallbacks/sites-classified.tsv`: 495 other, 141 input validation, 110 not found, 50 external services, 46 callback-related, 43 auth, 33 YAML/versions. The base has 918 and HEAD has 915; other workers added sites as well.

## Removed (8 sites)
| Commit | Sites | Change |
|---|---|---|
| `7a708875678` | `grade_student lti line items`, `grade_student lti result`, `gradebooks#update_submission lti result` | ports `update_line_item_result` and `mark_reviewed!` into the shared save path; also the muted save's `touch_context`, the excuse version order (`find_or_create_submission` assigns no user), and the real `request_id` on grade change audit rows (new `Ctx::request_id`) |
| `e5e3edc31a9` | `gradebooks#grade_summary unauthorized HTML` (4) | rights check before the course shell (fixes the redirect's extra `content_participation_counts` row); refusals render the course's unauthorized page on the grades tab |
| `9e070135138` | - | restores the module guard on grades; `7a708875678` had wrongly limited it |
| `38f0f4ad7a5` | `submissions#show plagiarism` | the Turnitin score in the header, with `can_view_plagiarism_report("turnitin")` and `course.turnitin_originality` |

## Left, and why
- `grade_student module completion`, `grade_student conditional release`: outside production Rails runs `multiple_module_actions` inline on every score change (`delay_if_production`), and conditional release queues a Progress job. Both need module progression evaluation ported.
- `grade_student observer alerts`, `post_submissions observer alerts`: `ObserverAlert`'s title is translated in the request locale, and the db grading layer has no locale. The fix is to pass a title closure, or the locale, through `GradeStudentOpts`.
- `* notifications exist` (3): broadcast policy notifications.
- `* enqueue *` (about 20): these turn a DB error into a fallback after writes. They aren't blockers, but they should become 500s.
- `* recomputation` in overrides and date_details (8): SubmissionLifecycleManager recompute, which is separate from the save callbacks.
- The remaining roughly 860 are input-shape, not-found, auth and external-service edge cases, not callback gaps. No reason among them had check-suite traffic at cp15 except those listed above.

## Gates
- Gate 1: `grading-fallbacks/common.sh lti` 8/8 (x3; wall-clock seconds in bodies masked); `grading-callbacks/common.sh gs` 5/5 (x2); `refuse` 2/2 (x2; per-user ENV values masked, and the first run after a restart differed only in the lazily built brandable CSS index); `tii` 7/7 (x2).
- Gate 2, both modes, all passing: submissions_api 403, grade_change_audit_api 39, gradebook_grade_edit 44, excuse_assignment 18, student_grades_page 18, weights_on_student_grades_page 23, k5_course_grades_student 21, assignments_peer_reviews 30, assignments_submissions_student 36, assignments_submissions_teacher 7, gradebook_turnitin 4. That is 643 examples.
- Gate 3: 321 + 64 + 79 `served="rust"` on the touched routes, 0 proxied.
- Gate 4: with `update_line_item_result` disabled (own worktree and target), `lti` dropped to 2/8; the 6 grade cases failed on `lti_results`.

## Cost
Rust +459/-100 over 15 files, including gate scripts. Slowed by 30 to 40 minute release builds in a private target dir, and by gate 2 truncating `canvas_test_6`: re-create `Account.site_admin` and restart the servers after each run.
