# w16 routes-rubrics-outcomes (slot 1)

## The list
183 unregistered or param-only rows in `rust/oracle/route-coverage.tsv` for rubric_assessments, rubric_associations, rubrics(_api), outcomes(_api), outcome_groups(_api), outcome_results, assessment_questions, question_banks, grading_schemes_json and grading_standards. 63 name an action the controller doesn't define publicly (resource `index/show/new/edit` on rubric_assessments, rubric_associations, assessment_questions, question_banks, outcomes, rubrics), leaving **120**. Filtered list: `/scratch/wave16-leftovers/routes-rubrics-outcomes/LOG.md`.

## Ported: 37 of 120
| commit | routes | gate 1 | gate 2 | served by Rust |
|---|---|---|---|---|
| `47cd7eadb4f` grading_schemes_json create, destroy, unarchive, grouped_list, used_locations (3 kinds), PUT account_default up to its write; PATCH grading_standards, question_banks, assessment_questions | 19 | `gs` 40/40, DB equal | 5 selenium files 53/53 external and rust | not measured (log rotated) |
| `a07577da16e` rubric_associations#destroy (course, API, account) | 3 | `rad` 11/11, DB equal | assignments_rubrics, speedgrader_rubrics, peer_review_rubrics 66/66 both | gate 1 only; no spec sends these DELETEs |
| `1f53f8f7008` context-less `/rubrics`, `/rubrics/:id`, `/rubrics/:id/assessments(/:id)`: Rails' "Context is required" 404 | 13 | `nc` 210/210 (every method, HTML/JSON/XHR, in/out) | no spec traffic | 10 of 210: logged-in HTML GET only; other methods, JSON and the logged-out login redirect fall back |
| `63ba7e234c0` (shared, see below), `f3a8dea84b1` outcome_groups account_chain (course, account) | 2 | `ac` 26/26, DB equal | outcome_groups_api_spec 98/99 both (same `:1263` failure), rubrics_teacher_spec 19/19 both | 23 of 26 (page=0 and a missing root group fall back before writes) |

Gate scripts: `rust/scripts/routes-rubrics-outcomes/run_gate.sh <gs|rad|nc|ac>` (twin fixtures, side a to Rails, b to Rust; logged-out and unauthorized users in every set).
Gate 4: `used_locations` without its manage check gave 3 teacher cases 200 instead of 403 (37/40); rubric_associations#destroy without `manage_rubrics` gave student and account teacher 200 instead of 403 (7/11).

Named fallbacks kept (all before any write): PUT account_default's write (recomputes every assignment using the default), destroying an association on an auditable assignment, one that changes assignment points or hits `assert_uniqueness`, global account_chain, translated account_chain text.

## Findings
- `any(handler)` inside `ported()` never runs the handler: `any` installs it as the method router's fallback, which `ported` replaces with the proxy. Gate 1 still said 210/210 because Rails answered both sides. Check `served="rust"` counts with every gate 1. No other `ported(any(..))` in the tree.
- `used_locations/:course_id` runs with the **course** as `@context` (`require_context` prefers `course_id`), so its Link header names the course id under `/accounts/`.
- `rubric_associations#destroy` JSON lists `context_id, workflow_state, [bookmarked on bookmark rows], rubric_id, id` first (ActiveRecord's attribute set); reproduced from observation.

## Left: 83
- rubric_assessments create/update/destroy/remind/export on every path (~40 rows): the assess/grade write path (`RubricAssociation#assess`, submissions, provisional grades, outcome results) is large and only partly ported in `speedgrader/rubric_assessments.rs`.
- rubric_associations create/update on course, API, account, user and assignment `/rubric` paths (~20): update has the cross-context rubric clone and `RubricAssociation.generate`; the assignment `/rubric` paths live in `assignments.rs` (assignments owner).
- `/users/:id/rubrics` and `/users/:id/rubric_associations` (~14): user context pages (`user_index`) not ported.
- outcomes HTML controller actions (details, results, alignments, add_outcome, create/update/destroy, list) and outcome_groups HTML writes (~30 counted with account copies); outcomes_api#destroy; enqueue_outcome_rollup_calculation; rubrics_api upload/upload_template/rubrics_by_import_id; rubrics llm_criteria (LLM, rule 6); question_banks#reorder; global account_chain.
None is blocked by a rule; they are unported for time.

## Cost
Start 2026-12-01 ~13:40 UTC. Rust lines added: ~620 (`git show --stat` over the 5 commits). Shared-layer changes: `63ba7e234c0` (`grading_config::context` made `pub(crate)`); `quizzes.rs` PATCH aliases in `47cd7eadb4f`. No new crates. Slowed by release builds (10-25 min each), two commit refusals after my own earlier commits moved HEAD, and the `any()` routing trap.
