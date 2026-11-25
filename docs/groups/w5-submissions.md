# Wave 5: submissions (slot 9)

Start 2026-11-24 22:00 UTC, porting stopped 23:30, gates done 01:20 UTC (Nov 25).
The Gemini worker was cut off by a quota error with all of its work uncommitted.
Opus took over at 22:00, rebuilt the leftovers, verified them in both modes, and committed them.

## Commits
- 657f65be8eb gradeable_students include[]=provisional_grades (moderators, permits_moderation?)
- ab696621baf speedgrader page and json for checkpointed discussions (has_sub_assignments)
- 45201b7f63b submissions/previews#show and anonymous_previews#show HTML (?preview)
- No shared-code commits. No new dependencies.

## Requests moved (cp4 fallbacks, then the final gate 2 run on HEAD 74ad921d82d)
| target | cp4 fallbacks | after |
|---|---:|---:|
| submissions/previews#show html view | 333 (+6 anonymous) | 223 preview GETs served by Rust, 2 fallbacks (originality_score) |
| speed_grader / speed_grader.json sub_assignments | 72 | 0 |
| gradeable_students provisional_grades | 50 | 0 (48 served by Rust) |

## Gates (on a build of HEAD 74ad921d82d)
1. HTTP parity, rust/scripts/submissions/http_diff.sh SLOT=9: 177 of 177 identical (140 reads, 37 writes).
2. Check-suite ids, Rust mode: 11 files, 745 examples, 0 failures (submissions_api 403, speedgrader 65,
   speedgrader_discussion_submissions 37, assignments_submissions_student 36, moderated_marking 30,
   assignments_peer_reviews 30, speedgrader_comments 26, speedgrader_teacher 22, excuse_assignment 18,
   assignments_submissions_teacher 7, graded_discussion_nav_buttons 6). External mode, same session:
   nav_buttons 6/6, discussion_submissions 37/37, submissions_api 403/403, moderated_marking 30/30.
3. Served by Rust during gate 2: 2471 served, 560 fallbacks. Top fallbacks in this group: submissions_api#update
   grading/complex write 128, submission_attempt_json discussion checkpoints 65, speed_grader.json submission
   attachments 34, submissions#show without ?preview 30.
4. Negative control: empty preview body. speedgrader_spec failed 28 of 65 and assignments_submissions_student
   failed 1 of 36. Reverted. A weaker break (rewriting text) failed nothing in speedgrader_comments_spec.

## Still a fallback
- submissions#show without ?preview (53): kept, see 27bc8169081 (quiz students are sent elsewhere).
- submissions_api#update grading/complex write (259) and submission_attempt_json checkpoints (110): not started in time.
- previews: unauthorized, flash notice, kaltura, student_annotation, LTI launch, originality, canvadocs, user_content rewrites.
- One regression found and fixed before commit: checkpoints_parent? now reads the course account's flag, as Rails does.
- Discarded leftovers (patches in /scratch/wave5-cancelled/submissions-*.patch): peer_reviews allocate dates
  (needed helpers from discussions_store.rs, which another worker owns) and unregistered `_method` POST handlers.
