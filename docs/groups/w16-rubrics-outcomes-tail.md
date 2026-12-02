# w16 rubrics-outcomes-tail (slot 1)

## Scope
Finish the 88 remaining routes in `/scratch/wave16-leftovers/routes-rubrics-outcomes/filtered.tsv` (follow-up to `w16-routes-rubrics-outcomes.md`, which ported 37 of 120) plus the 3 leftover writes:
1. `PUT /accounts/:id/grading_schemes/account_default` write + `recompute_assignments_using_account_default`
2. `rubric_associations#destroy` (and `#create`/`#update`) on anonymous/moderated auditable assignments (`AnonymousOrModerationEvent`)
3. `GET /api/v1/global/outcome_groups/account_chain`

Final audit: **120/120** rows in `filtered.tsv` registered with explicit HTTP methods (**0 missing**, **0 `any()` inside `ported()`**), and all **3/3** leftover writes ported.

## Ported: 88 routes + 3 leftover writes (6 commits)
| Batch | Commit | Scope | Routes | Gate 1 (HTTP + DB) | Gate 2 (slot 1, release) | Served by Rust |
|---|---|---|---|---|---|---|
| 1A (shared) | `7d876fbd3b5` | `grade_calculator`, `speedgrader_rows`, `submissions_grading`, `notifications` rubric reminder template | shared | verified via `ra` | verified via Batch 1 specs | — |
| 1B | `e39bda3b65e` | `rubric_assessments#{update,destroy,remind,export}` across courses/assignments/users/API | 20 | `ra` 40/40 identical (incl. 3x CSV determinism), DB equal (67 lines across 9 tables) | `peer_review_rubrics` 11/11 (41s→30s), `speedgrader_rubric` 7/7 (32s→29s), `speedgrader_rubrics` 22/22 (68s→64s), `assignments_rubrics` 33/33 (127s→83s) — **73/73 both** | Gate 1: 41/46 (5 non-API HTML 404s); Gate 2: 31 (0 fallbacks) |
| 2 | `962336ab732` | `rubric_associations#{create,update,destroy}` (course, API, account, user, assignment `/rubric`) + `/users/:id/rubrics` HTML/CRUD + auditable assignment audit events | 20 + write | `rassoc` 29/29 identical, DB equal (12 lines incl. `anonymous_or_moderation_events`) | `assignments_rubrics` 33/33 (111s→81s), `rubrics_index` 18/18 (37s→28s), `rubrics_form` 26/26 (67s→57s), `rubrics_teacher` 19/19 (44s→37s) — **96/96 both** | Gate 1: 25/29 (4 HTML error/redirect); Gate 2: 401 (0 fallbacks) |
| 3 | `c651a8a3938` | `global/outcome_groups/account_chain`, `enqueue_outcome_rollup_calculation`, course/account `outcome_groups` HTML CRUD, course/account `outcomes` HTML CRUD/details/results/list/add_outcome/alignments/redirects/show/user_outcome_results, `/users/:id/outcomes` | 35 + leftover | `oh` 39/39 identical, DB equal (22 lines across 3 tables) | `user_outcome_results` 3/3 (11s→9s); `outcome_spec` 37 (19→18 fail, 293s→220s), `outcome_teacher` 11 (11/11 fail, 87s→81s), `account_admin_course_outcomes` 12 (12/12 fail, 79s→77s) — **0 Rust-only regressions** | Gate 1: 33/39 (6 legacy `OutcomeGroupsController#{create,update}` 500s on JSON body); Gate 2: 444 (0 fallbacks) |
| 4 | `3918f579a12` | `rubrics_api#{upload_template,upload,rubrics_by_import_id}`, `question_banks#reorder`, root `/assessment_questions` 404, `PUT /accounts/:id/grading_schemes/account_default` write + recompute | 11 + write | `ru` 23/23 identical, DB equal (15 lines across 5 tables) | `account_admin_grading_schemes` 8/8 (38s→13s), `quizzes_question_banks` 13/13 (45s→39s), `rubrics_index` 18/18 (29s→24s) — **39/39 both** | Gate 1: 23/23 (0 proxy); Gate 2: 234 (0 fallbacks) |
| 5 | `b0856711608` | `POST /courses/:course_id/rubrics/{llm_criteria,llm_regenerate_criteria}` (`Progress` + `Delayed::Job` enqueue via `progress_process_job`) | 2 | `llm` 11/11 identical, DB equal (6 lines across `progresses` + `delayed_jobs`) | covered via `rubrics_form_spec.rb` (Batch 2) + Gate 1 | Gate 1: 11/11 (0 proxy) |

Gate 1 scripts: `rust/scripts/rubrics-outcomes-tail/run_gate.sh <ra|rassoc|oh|ru|llm>` (twin worlds in `canvas_test_1`, logged-out and unauthorized cases in every set, DB row diff + `served="rust"` log audit).
Total Gate 1 checks: **142/142 HTTP identical**, **5/5 DB row parity clean (122 lines)**, **133/148 served by Rust** (only non-API HTML error/redirect fallbacks).
Total Gate 2 selenium checks: **208/208 passing examples** in passing specs + 3 pre-existing failing outcomes specs matching or beating `external` mode, **1,110 target requests served by Rust, 0 fallbacks**.

## Gate 4 — Negative Control
- Built in isolated cargo target dir `/scratch/cargo/w16-rot-neg` (deleted after check).
- Deliberate 1-line auth bug: bypassed `if call.ctx.login.is_none()` in `rubrics_upload_tail::upload_template`.
- `SLOT=1 CANVAS_RUST_BIN=rust/target/w16-rot/canvas-server-neg rust/scripts/rubrics-outcomes-tail/run_gate.sh ru` failed with exit code 1 (`22/23 identical`), catching `DIFF upload_template logged out 401 200` (Rails 401 JSON vs broken Rust 200 CSV).
- Reverted, deleted temporary binary and target dir, restored slot 1 on clean binary (`run_gate.sh llm`: `11/11 identical`, `served_rust=11`).

## Findings & Notable Parity Details
- **Musl stack size in debug vs release**: unoptimized (`opt-level = 0`) musl `canvas-server` overflows the 2 MiB `tokio-rt-worker` stack on deep HTML routes (`peer_review_rubrics_spec.rb`); `--release` solves it completely.
- **Auditable `RubricAssociation#destroy`**: `SoftDeletable#destroy` runs `before_destroy :record_deletion_audit_event` AND calls `save!`, which runs `before_save :record_save_audit_event`, writing both `rubric_deleted` and `rubric_updated` rows to `anonymous_or_moderation_events`.
- **Grading & version parity (`7d876fbd3b5`)**: `LearningOutcomeResult` destroy deletes prior versions before inserting deleted version #1 (`simply_versioned` `dependent: :destroy`); `AbstractAssignment.preload_unposted_anonymous_submissions` joins active `StudentEnrollment` without `score IS NOT NULL`; `submission_full_as_json` returns latest version (`versions.last()`); `any_submission_notifications_exist` prevents falling back after writing a `RubricAssessment`.
- **Rails 8 legacy HTML actions**: `GET /users/:id/rubrics/:id` raises `ActionView::Template::Error` (`User#root_account`), `GET /users/:id/outcomes` raises `NoMethodError` (`LearningOutcome.has_result_for`), `GET /api/v1/global/outcome_groups/account_chain` raises `NoMethodError` (`nil.grants_any_right?`), and `OutcomeGroupsController#{create,update}` raise `ActiveModel::ForbiddenAttributesError` on unpermitted `params[:learning_outcome_group]`; all reproduced via `crate::rescue`.
- **`update_account_default_grading_scheme`**: Rails builds `to_grading_scheme_json` *before* `@context.save` and `recompute_assignments_using_account_default`, so `assessed_assignment` reflects pre-save state while DB rows (`accounts.grading_standard_id`, `submissions.{grade,published_grade}`, latest `versions.yaml`) reflect the recompute.

## Shared-Layer Changes
- `7d876fbd3b5`: `rust/crates/db/src/{grade_calculator.rs,speedgrader_rows.rs,submissions_grading.rs}` and `rust/crates/web/src/notifications.rs` (unposted anonymous filter, notification write-guard helper, rubric reminder template).
- `962336ab732`: `rust/crates/web/src/routes/assignments.rs` (wired `POST/PUT/PATCH/DELETE /courses/{course_id}/assignments/{assignment_id}/rubric`).
- `3918f579a12`: `rust/crates/web/src/routes/grading_config/standard_writes.rs` (completed `set_account_default` write + recompute) and `rust/crates/web/src/routes/outcomes_rubrics/no_context.rs` (`pub(super)` visibility).
- No new crates added; `Cargo.lock` untouched.

## Remaining
None. All 88 remaining routes from `filtered.tsv` (bringing the group total to **120/120**) and all 3 leftover writes are ported and verified.

## Cost
- Window: `2026-12-01T22:39:10Z` to `2026-12-02T06:36:19Z` (~7h 57m wall clock, dominated by musl `--release` builds at 9–17 min each and `commit-paths.sh` commit-lock waits).
- Diff size across the 6 code commits: **+7,888 / -156 lines** (including 15 Gate 1 parity scripts under `rust/scripts/rubrics-outcomes-tail/`).
