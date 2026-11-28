# Wave 12 slot 5: submissions-writes

UTC 2026-11-27 15:40 to 2026-11-28 02:50. Rust lines +877 / -69 in `crates/` over 4 commits,
plus 8 parity scripts in `rust/scripts/submissions-writes/`. Ruby covered: the submissions row
of route-groups.md (2,387 lines), plus `files#create_pending` intents.

| Commit | What it moved (cp11 requests) |
|---|---|
| `13daa4d9885` | Versioning drift: plain saves now version like `simply_versioned` (first version or rewrite the current one; `with_versioning` always versions). Data fix, 0 proxied |
| `c55802b0a74` | `create_pending` submit / graded-discussion / `attach_discussion_file` / temporary intents (13), submission `media_comment` (3), `attachment_id` among versioned attachments |
| `ca861944bbc` | `grade_student` on quiz submissions: `set_final_score` (4); SIS course/user ids (1); `api_find` 404 on a non-numeric id (1); API comment `attempt` nil like Rails |
| `9d8b669c4d5` | Provisional SpeedGrader comment (2); `submissions_clear_unread` (1); 422 for an invalid read item (1); web upload form extension check (1) |

27 of the 29 cp11 requests whose fallbacks live in my files are ported.

Shared-layer changes: `files.rs` `files_create_pending` now hands non-upload intents to
`routes/submissions/pending.rs` (backwards-compatible). `serializers/submission.rs` serves
`media_comment`. `serializers/submissions_ext.rs` adds `attachment_id` to versioned
attachments. `resolve_course_or_section` and `get_user_considering_section` accept SIS ids
for every submissions route, reads included.

## Gates (slot 5, final build on `ef113519e43` plus my changes)
1. Parity: `ver_diff` 14/14 (12/14 before the fix), `pending_diff` 15/15, `media_diff` 8/8,
   `quiz_diff` 5/5 (version YAML included), `sis_diff` 7/7, `read_diff` 5/5, `upload_diff` 3/3,
   `moder_diff` 2/2. Refused cases are included (outsider, wrong user, non-admin). Ids,
   uuids, signatures and timestamps are masked because each server writes its own twin rows.
2. Check suite, external vs Rust: submissions_api 403/403 both. srgb_grading 30/30 both.
   grade_detail: Rust 83/84 with 1 flake (passes on rerun), external 79/84. Also 0 failures
   in both modes for assignments_student 35, discussions new/edit/reply_attachment 59/70/9,
   gradebook 54, gradebook_grade_edit 44, submission_comments_api 23, speedgrader_moderated 9
   and speedgrader_comments 26.
3. Served by Rust: `/files/pending` 13/13. 0 fallbacks for `grade_student quiz`, media_comment,
   comment not grader, multipart, clear_unread and invalid item. 163/164 submission PUTs (the
   other is the invalid item, before that fix). The moderated spec's 2 remaining proxies are
   `gradebooks#update_submission provisional grading` (slot 13).
4. Negative control: the pre-fix versioning binary fails ver_diff 12/14 (reply_to_entry first
   grade writes no version). Removing `provisional_grade_id` fails moder_diff 0/2.

## Left (real blockers)
- `submissions#resubmit_to_turnitin` (1): needs the external Turnitin service.
- `submissions#create html rewrite` (1): waits on slot 17's `process_incoming_html_content`.
  Their worktree already wires it into `submissions#create` body.
- `non-numeric student_id` (3) is `students/submissions`, a read. Slot 6 has it queued; the new
  `sis_user_id` helper in `submissions.rs` can serve it.

`canvas_db::submissions_grading::submit_homework` is `pub`, so `routes/graphql` can call it
for graphql-writes' peer-review comment and graded `CreateDiscussionEntry` work.
