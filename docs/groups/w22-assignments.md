# Wave 22: assignments (slot 6)

Area: `rust/crates/web/src/routes/assignments.rs` and
`rust/crates/web/src/routes/assignments/`. Shared pieces sit in
`rust/crates/db/src/assignment_slm.rs` (new), `notify_store.rs`,
`submissions_grading.rs`, `assignments_store.rs` and
`rust/crates/web/src/notifications.rs`.

## Counts

| Metric | Before (`e132e0b48a8`) | After |
|---|---:|---:|
| `Fallback(` in `routes/assignments*` | 195 | 174 |
| cp21 proxied hits in area (check suite) | 0 | 0 |
| Unregistered routes in area | 0 | 0 |

The gate-2 rust run (13 check-suite files that hit the touched
controllers) proxied 0 of 2,876 requests.

## Commits

1. `7d084d0d672` rust: shared SLM, late policy and override notify
   - `canvas_db::assignment_slm::recompute`: Rails'
     `SubmissionLifecycleManager` for test-mode inline runs.
     - It creates and deletes moderation selections.
     - For anonymous or moderated assignments it writes
       `submission_updated` audit events with `{due_at:[old,new]}`.
     - On a single-assignment run it calls
       `LatePolicyApplicator.for_assignment`
       (`late_policy_applicator_for_assignment` in
       `submissions_grading.rs`).
   - `notify_store::write_full_ctx`: delayed messages can take another
     context (an `AssignmentOverride`). Stream items drop the context
     when the asset has none. `write_full` keeps its old behavior.
   - `notifications.rs`:
     - `Assignment Due Date Override Changed`;
     - the override asset and the per-recipient due date
       (`overridden_for`);
     - `plan_assignment_override`.
2. `cf85995c487` assignments: port SLM, grading period and notify paths
   - Removed every "SubmissionLifecycleManager" and "test_mode sync SLM"
     fallback. REST create and update, LOD, checkpoints, duplicate,
     quizzes2, page assignments and override CRUD now run `slm::recompute`.
   - Closed grading periods (`SubmittablesGradingPeriodProtection`):
     - `closed_period_field_errors` checks editable fields in column
       order, with title renamed to name and workflow_state to published;
     - the LOD unlock/lock checks;
     - `in_closed_grading_period` is read before the save;
     - `update_grading_period_grades` runs on update, LOD and checkpoints.
   - Override broadcasts on create, update, batch_create and batch_update
     use `notify_change?` and per-user due dates.
   - Duplicate:
     - an `assignment_created` audit event and a post policy for
       anonymous or moderated assignments;
     - version counts and `lti_context_id` handled as Rails does.
   - Override destroy keeps `student_ids` and drops the version lead's
     `title` for a titled ADHOC override.
   - LOD writes an `assignment_updated` audit event for auditable
     assignments.
   - Gate scripts are in `rust/scripts/w22-assignments/` (sets `slm`,
     `gp`, `notify`, `loc`).
3. `2d5ab94ce1f` assignments: due date notices with overrides
   - `Assignment Due Date Changed` on REST and LOD updates of an
     assignment that has active overrides.
   - It excludes `participants_with_overridden_due_at` and the observers
     linked only through them
     (`notify_store::course_participants_with_observers_by_date_excluding`,
     `notifications::plan_assignment_excluding`).

## Gates

- **Gate 1, build2 (all on slot 6):**
  - slm: 24 of 25 identical. The one difference, "late create past
    due", proxies on purpose; only a random `anonymous_id` differs.
  - gp: 29 of 29.
  - notify: 11 of 11.
- **Gate 1, build3:** notify 15 of 15 in one full run.
  - Other full runs showed only the order of message recipients
    differing, in 1 to 3 cases, and the cases changed between runs.
  - "lod due with override params" proxies to Rails, so in it Rails
    differed from itself. Rails reads participating users without an
    ORDER BY, so the order follows the query plan.
  - Run alone, each case matches.
- **Gate 2:**
  - build2: 13 check-suite files, 439 of 439 in external and in rust
    mode, 0 proxied.
  - build3: the same 13 files, 439 of 439 in rust mode, 0 proxied.
    External mode was not rerun: Rails is unchanged since build2.
  - The files are `assignment_overrides_spec`,
    `quiz_assignment_overrides_spec`, `quizzes_api_spec`,
    `grading_periods_api_spec`,
    `assignments_multiple_grading_periods_spec`,
    `assignments_moderated_spec`, `assignments_anonymous_moderated_spec`,
    `discussion_duplications_spec`, `student_grades_late_policies_spec`,
    `gradebook_late_policy_spec`, `assignment_edit_spec`,
    `assignments_create_edit_assign_to_spec` and `assignments_spec`.
- **Gate 4:**
  - Mutation 1 skipped `OverrideBroadcast::send`: 7 of 11 notify cases
    showed row diffs, and the 4 cases that should not notify still
    matched.
  - Mutation 2 dropped the REST exclusion: "asg update due with
    overrides" then sent the message to the excluded Spanish-locale
    student.

## Behavior changes for other areas

- `checkpoints::check_checkpoints_supported` no longer falls back for
  the SLM. Its graphql, discussions and modules callers now run the
  checkpoint SLM inline.
- `notify_store::write_full` and `notifications::plan_assignment` are
  wrappers whose output is unchanged.

## What is left (174)

Everything left is inside this area. Most of it is large and rarely
reached; cp21 had no proxied hits here. By family:

- **Locale pages** (about 10, `pages.rs`): `assignments#show`, edit
  and new under a non-English locale. Gate 1 showed i18n gaps in the
  templates, so I reverted my attempt.
- **quiz_lti / New Quizzes and external tools** (about 30, `pages.rs`,
  `tool_page.rs`, `api_crud.rs`): LTI 1.3 launches, `assignment_menu`
  placement, quiz_lti create and update, plagiarism and asset
  processors. These need the lti-tools launch helpers.
- **Linked topics and quizzes on update** (about 15, `api_crud.rs`):
  the topic and quiz saves Rails makes when their assignment changes.
- **Regrades** ("assignment update regrades graded submissions"):
  `update_student_submissions` re-scores graded submissions when points,
  grading_type or grading_standard change. It needs the grading
  owner's `grade_to_score` and versions.
- **Late policy on create** ("assignment create late policy"):
  `LatePolicyApplicator` on a new record writes versions in another
  YAML order, with a request id and a `context_module_action` job.
- **Sub-assignments and checkpoints** (about 12): checkpoint creation
  on update, override sub-assignment syncs, and checkpoint required
  replies.
- **Broadcasts still proxied**:
  - publishing with overrides (`Assignment Created` filters its asset
    per recipient, observers included);
  - LOD with `assignment_overrides` (the sync path does not broadcast
    per override yet);
  - differentiated-assignment visibility;
  - `points_resave`.
- **Destroy cascades, duplicate side tables and retry_alignment_clone**
  (about 10).
- **Horizon, kaltura and a11y** (5): these need those features' own
  ports.
- **GraphQL and discussion-topic callers** (about 8): their own
  validation renders.
