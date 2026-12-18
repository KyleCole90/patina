# w31 graphql-assignments (slot 1)

Opus medium. I ported seven UI GraphQL documents from Rails to Rust, with
real fields and resolvers and no generic null resolver. Every replay ran on
slot 1's DB (canvas_test_1) with time frozen at 2026-12-12 12:00Z. Nothing
was sent to an external host.

## Result

`rust/scripts/graphql/w30/probe.py rust/scripts/graphql/w30/teacher.py`.
Each write case starts from the same restored seed and diffs every
public table.

| Document | Cases | Before (w30 binary) | After |
|----------|-------|---------------------|-------|
| GetTeacherAssignment | ta-* | 7/60 identical across the 60 read cases | 12/12 |
| GetTeacherAssignmentDeprecated | tad-* | (in the 60 above) | 12/12 |
| SearchStudents | ss-* | (in the 60 above) | 36/36 |
| SetWorkflow (updateAssignment) | sw-* | not served | 14/14 |
| SaveAssignment (updateAssignment) | sa-* | not served | 7/9 |
| CreateSubmission | cs-* | not served | 29/29 |
| CreateSpeedGraderSubmissionComment | sgc-* | not served | 15/15 |
| **All** | | **7/60** | **125/127, all served by Rust** |

G2 (both-modes.sh, SLOT=1, external then rust):

| Spec | external | rust |
|------|----------|------|
| grades/speedgrader/speedgrader_comments_spec.rb | 27 examples, 1 failure | 27 examples, 1 failure (same media-button example) |
| assignments_v2/student_comment_spec.rb | 9, 0 failures | 9, 0 failures |
| assignments_v2/assignment_locked_spec.rb | 7, 0 failures | 7, 0 failures |
| assignments_v2/teacher_assignment_spec.rb, teacher_assignment_edit_spec.rb, student_assignment_spec.rb | all pending | not run |

The three pending files call `specs_require_sharding`, which needs a
multi-tenancy plugin, so every example is pending in this setup.

G4: a mutant that skipped the course touch after `updateAssignment` saves
made 13 sw-/sa- cases differ on `courses`. The source was then reverted
and rebuilt, and the final binary is the one measured above.

## What changed

- `ops_w31_assignments/` (teacher, search, update, submit) and
  `db/src/graphql_w31_assignments.rs`: the read resolvers, and
  `updateAssignment` and `createSubmission` with Rails' validations,
  side effects and jobs.
  - `updateAssignment` covers restore, delete, overrides and version
    lead order.
  - `createSubmission` covers every submission type and its validation
    errors, proxy owners, and the copy to the submissions folder.
- `createSubmission` also follows GraphQLController's
  `prep_page_view_for_submit`.
  - A relay id or a missing row gives the API 404, after the mutation has
    already run.
  - Otherwise it logs a participate-level asset access, but only when the
    response has no errors, as `disable_page_views` does.
- The SpeedGrader comment reuses `ops_wave6`'s comment handler through a
  new `CommentDoc` enum: draft, attempt and payload shape.
  - When a comment posts a submission, the save's jobs and the stream
    update now run, as `update!(posted_at:)` does in Rails. This holds for
    every comment document.
- Shared helpers:
  - `submit_homework_with` (proxy submitter, resource link key)
  - `asset_access::log_participate_assignment`
  - the `use_earliest` singleton for `update_body_word_count`
  - per-recipient stream `read_state`
  - `UpdateEntry::Mutation`
- `Restore` moved from web-courses to web-core, and
  `copy_attachments_to_submissions_folder` moved from web-submissions to
  web-core. Both moves are unchanged code.
- `probe.py` masks random 40-char tokens such as `attachments.uuid`.

## Landed

| SHA | What |
|-----|------|
| `c1c178f142e` | Port the w31 assignment GraphQL documents |
| `76659f3f4a1` | Add the w31 assignment GraphQL replay cases |

## What's left

- **sa-dates and sa-clear-due.** `notification_policies` and
  `delayed_messages` rows match, but their ids are one higher in Rust.
  `notify_store::burn_duplicate_policy_id` burns one id, modeling a
  duplicate `create!` that the Rails REST path makes. In this mutation
  request Rails doesn't burn one. Finding why needs a look at how the
  policies are preloaded.
- **sgc-empty (dropped from the cases).** Rails logs an `error_reports`
  row with a backtrace for an empty comment, and its contents can't be
  compared.
- **cs-proxy.** Rails answers "not found" because the seeded teacher
  lacks `proxy_assignment_submission`. The case therefore covers the
  denial, not a proxied submit.
