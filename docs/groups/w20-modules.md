# Wave 20: modules (slot 16)

Area: `routes/modules`, `routes/pacing`, `routes/grading_config`.

## Changed

Commits, queued in this order (the commit queue was hours deep, so this
report lists their subjects; find them with `git log --grep`):
"web: helpers for range errors and own contexts",
"grading_config: logged out, pages, inline cleanup",
"modules: integer overflow raises where Rails does",
"pacing: contexts, zones, publish and bulk routes".

- **Shared** (`api/raised.rs`, `api/paginate.rs`, `api/error.rs`):
  `raised::{int4, before_write, param_to_i, ar_integer, receiver}` for
  ActiveModel's 4-byte integer `RangeError` and Ruby 3.4's `NoMethodError`
  receiver names; `paginate::ruby_to_i128` is public;
  `error::record_invalid` answers an API `RecordInvalid` (422,
  `Api::Errors::Reporter.to_hash`). `Ctx::skip_context_enrollment` and
  `after_write::note_context` serve actions that load their own context
  (no enrollment activity; the report's `t=`/`i=` meta). The team glob
  now matches a `**/` inside a pattern (`app/controllers/course_pacing/**/*`
  reported `unknown` instead of `learning-experience`).
- **Pacing**
  - The cp19 proxied reasons: boolean params cast like ActiveModel (a blank
    or null value reaches the NOT NULL column and raises), a scalar or
    mixed `selected_days_to_skip` is dropped like `permit` drops it, and an
    unpublished pace create answers `nil.queued?` after its write.
  - New routes: `course_pacing/:id/publish`,
    `course_pacing/bulk_create_enrollment_paces`,
    `bulk_student_enrollments/student_bulk_pace_edit_view`.
  - `load_context`: an `enrollment_id` or `course_section_id` param names
    the context (`PaceContext`); a `StudentEnrollment` finds paces through
    its student, other enrollments have no `course_paces`.
  - Course zones: `PaceZones` computes `start_date`/`end_date` (rendered in
    UTC like `JsonTimeInUTC`) and `compress_dates`' due dates in the
    course's zone and reads stored times in the request's
    (`ensure_utc_course` is gone).
  - `load_and_run_progress`: a queued progress with no job runs again; one
    whose job is gone fails and a new publish progress is queued.
  - `blackout_dates#bulk_update` validates every row first (the action is
    one transaction) and answers `RecordInvalid`'s 422; an unchanged row is
    not written, and the reload has Rails' heap order (no ORDER BY). `blackout_dates#create/update` share the casts and
    validations.
- **Grading config**
  - Off-API 404s and refusals render in their context
    (`not_found_at`/`unauthorized_at`), the API routing 404 is the JSON one.
  - New routes: `GET accounts/:id/grading_periods`,
    `PATCH courses/:id/grading_periods/batch_update`.
  - Logged out: `ApplicationController`'s `require_user` answers 401 before
    any context loads.
  - Test mode: a grading period set's destroy, and a legacy course set's
    last period destroy, run `cleanup_associations_and_recompute_scores`
    inline as `delay_if_production` does; there the score statistics read
    the recomputed scores.
- **Modules**: integer overflow in module and item writes raises
  ActiveModel's `RangeError` where Rails does: before any write
  (requirement_count, indent, the create transaction), or after the save
  (`set_position`'s `insert_at`). An indent overflow on a module move
  raises inside `remove_from_list`'s transaction, so nothing is written. Module param shapes answer Rails'
  TypeError/NoMethodError or `permit`'s drop.

## Gates

- Gate 1 (`rust/scripts/w20-modules/run.sh pacing|grading|modules`, slot
  16; teacher, student and logged-out cases): pacing 147/147, modules
  42/42, grading 71/73. The two grading rows are `submissions.updated_at`
  set by SQL `now()` in the inline recompute, which differ between any two
  runs (Rails against itself shows them too).
- Gate 2, rust mode, 38 check-suite files (grading periods/standards API
  and selenium, context modules API and selenium, course paces selenium,
  blueprint modules): all pass except
  `performance_update/context_modules_teacher_spec.rb[1:1:1:7]` ("deletes
  a module item"), a selenium `URI::InvalidURIError` while recovering from
  a stale element; it passes in external mode and is the flake
  w13-modules-migrations notes. One selective-release tray example
  (`[1:4:1:7]`, a jQuery selector error in the spec helper) passed on rerun.
- Gate 4: dropping Rails' heap order (adding `ORDER BY id` to the blackout
  bulk_update reload) fails gate 1's "blackout bulk partial update".
- Write safety: `check.py` reports 0 fallbacks after a write.

## Left

`Fallback(` sites: modules 248 -> 231, pacing 93 -> 75, grading_config
92 -> 85. What remains is input-shape and data edge cases, each pre-write:

- Pacing: create in a section or student-enrollment context (the pace is
  built through the context with or without a `course_id` param, so the
  save may succeed); date over/underflow and unparseable dates in
  `compress_dates`; YAML edge values in stored settings; pace items
  without a tag or position; student paces with several enrollments or
  from another course; a blackout date given as a number (Rails' INSERT
  raises `PG::DatatypeMismatch`).
- Grading config: non-hash/non-list/non-boolean param shapes, standards
  outside the context's account chain, non-numeric weights, used-locations
  filters, `update_attribute` validations, and the HTML create actions
  (406/401 through Rails' `respond_to`).
- Modules: `item_redirect` locks with overrides and unlock jobs,
  `select_mastery_path` jobs, requirement and reorder param shapes,
  `toggle_collapse` without a saved progression.

Owner for what is left: the modules/pacing area worker of the next wave.
