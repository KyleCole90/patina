//! Route group `outcomes-rubrics`:
//! - `OutcomeResultsController` (`outcome_rollups`, `outcome_mastery_distribution`,
//!   `outcome_results`, `contributing_scores`, `assign_outcome_order`)
//! - `OutcomeGroupsApiController` (`root_outcome_group`, `outcome_groups`, `outcome_group_links`,
//!   `subgroups`, `outcomes`, `import` across course, account, and global contexts)
//! - `OutcomesApiController` (`outcomes#show`, `#update`, `outcome_alignments`)
//! - `OutcomeImportsApiController` (`show`, `created_group_ids`)
//! - `OutcomeProficiencyApiController` (`show`, `create`)
//! - `RubricsApiController` (`index`, `show`, `used_locations`, `upload_status`, `download_rubrics`)
//! - `LearningMasteryGradebookSettingsApiController` (`show`, `update`)
//! - `LmgbUserDetailsController` (`show`)
//! - `LiveAssessments::{Assessments,Results}Controller` (`index`, `create`)

pub use canvas_web_core::routes::outcomes_rubrics::*;
mod academic_benchmark;
mod assessment_imports;
pub(crate) mod callbacks;
pub(crate) mod common;
pub(crate) mod html;
mod live_assessments;
pub use live_assessments::generate_submissions;
mod no_context;
mod lmgb;
mod outcome_groups;
pub use outcome_groups::import_group_job;
pub use outcome_results::rollup_job;
mod outcome_imports;
mod outcome_proficiency;
mod outcome_results;
mod outcomes_api;
pub use outcomes_api::{CALCULATION_METHODS, default_calculation_int};
pub(crate) mod outcomes_service;
mod outcomes_html_extra;
mod rubrics_api;
mod rubrics_llm;
mod rubrics_upload_tail;
pub(crate) mod rubrics_writes;

use axum::Router;
use axum::routing::{get, post, put};

use super::ported;
use crate::AppState;

pub fn routes() -> Router<AppState> {
    use academic_benchmark as ab;
    use live_assessments as la;
    use outcome_groups as og;
    use outcome_imports as oi;
    use outcome_proficiency as op;
    use outcome_results as or;
    use outcomes_api as oa;
    use outcomes_html_extra as ohe;
    use rubrics_api as ra;
    use rubrics_llm as rllm;
    use rubrics_upload_tail as rut;
    use rubrics_writes as rw;

    Router::new()
        // RubricAssessmentImportsController (`GET .../imports` is `rubric_assessments#show`: ActionNotFound)
        .route(
            "/courses/{course_id}/assignments/{assignment_id}/rubric/assessments/imports",
            ported(post(assessment_imports::create).get(super::chrome::routing_not_found_route)),
        )
        .route(
            "/courses/{course_id}/assignments/{assignment_id}/rubric/assessments/imports/{id}",
            ported(get(assessment_imports::show)),
        )
        // OutcomeResultsController (6 actions + CSV format route, 390 reqs)
        .route("/api/v1/courses/{course_id}/outcome_rollups", ported(get(or::rollups_api)))
        .route("/courses/{course_id}/outcome_rollups", ported(get(or::rollups_html_route)))
        .route("/courses/{course_id}/outcome_rollups.csv", ported(get(or::rollups_csv_route)))
        .route("/api/v1/courses/{course_id}/outcome_mastery_distribution", ported(get(or::mastery_distribution)))
        .route("/api/v1/courses/{course_id}/outcome_results", ported(get(or::index)))
        .route("/api/v1/courses/{course_id}/outcomes/{outcome_id}/contributing_scores", ported(get(or::contributing_scores)))
        .route("/api/v1/courses/{course_id}/assign_outcome_order", ported(post(or::outcome_order)))
        .route(
            "/api/v1/enqueue_outcome_rollup_calculation",
            ported(post(ohe::enqueue_outcome_rollup_calculation)),
        )
        // OutcomeGroupsApiController (28 actions, 183 reqs)
        .route("/api/v1/courses/{course_id}/root_outcome_group", ported(get(og::course_redirect)))
        .route("/api/v1/accounts/{account_id}/root_outcome_group", ported(get(og::account_redirect)))
        .route("/api/v1/global/root_outcome_group", ported(get(og::global_redirect)))
        .route("/api/v1/courses/{course_id}/outcome_groups", ported(get(og::course_index)))
        .route("/api/v1/accounts/{account_id}/outcome_groups", ported(get(og::account_index)))
        .route("/api/v1/courses/{course_id}/outcome_group_links", ported(get(og::course_link_index)))
        .route("/api/v1/courses/{course_id}/outcome_groups/account_chain", ported(get(og::course_account_chain)))
        .route("/api/v1/accounts/{account_id}/outcome_groups/account_chain", ported(get(og::account_account_chain)))
        .route("/api/v1/global/outcome_groups/account_chain", ported(get(ohe::global_account_chain)))
        .route("/api/v1/accounts/{account_id}/outcome_group_links", ported(get(og::account_link_index)))
        .route(
            "/api/v1/courses/{course_id}/outcome_groups/{id}",
            ported(get(og::course_show).put(og::course_update).delete(og::course_destroy)),
        )
        .route(
            "/api/v1/accounts/{account_id}/outcome_groups/{id}",
            ported(get(og::account_show).put(og::account_update).delete(og::account_destroy)),
        )
        .route(
            "/api/v1/global/outcome_groups/{id}",
            ported(get(og::global_show).put(og::global_update).delete(og::global_destroy)),
        )
        .route(
            "/api/v1/courses/{course_id}/outcome_groups/{id}/outcomes",
            ported(get(og::course_outcomes).post(og::course_link_create)),
        )
        .route(
            "/api/v1/accounts/{account_id}/outcome_groups/{id}/outcomes",
            ported(get(og::account_outcomes).post(og::account_link_create)),
        )
        .route(
            "/api/v1/global/outcome_groups/{id}/outcomes",
            ported(get(og::global_outcomes).post(og::global_link_create)),
        )
        .route(
            "/api/v1/courses/{course_id}/outcome_groups/{id}/outcomes/{outcome_id}",
            ported(put(og::course_link_existing).delete(og::course_unlink)),
        )
        .route(
            "/api/v1/accounts/{account_id}/outcome_groups/{id}/outcomes/{outcome_id}",
            ported(put(og::account_link_existing).delete(og::account_unlink)),
        )
        .route(
            "/api/v1/global/outcome_groups/{id}/outcomes/{outcome_id}",
            ported(put(og::global_link_existing).delete(og::global_unlink)),
        )
        .route(
            "/api/v1/courses/{course_id}/outcome_groups/{id}/subgroups",
            ported(get(og::course_subgroups).post(og::course_create)),
        )
        .route(
            "/api/v1/accounts/{account_id}/outcome_groups/{id}/subgroups",
            ported(get(og::account_subgroups).post(og::account_create)),
        )
        .route(
            "/api/v1/global/outcome_groups/{id}/subgroups",
            ported(get(og::global_subgroups).post(og::global_create)),
        )
        .route("/api/v1/courses/{course_id}/outcome_groups/{id}/import", ported(post(og::course_import)))
        .route("/api/v1/accounts/{account_id}/outcome_groups/{id}/import", ported(post(og::account_import)))
        .route("/api/v1/global/outcome_groups/{id}/import", ported(post(og::global_import)))
        // OutcomesApiController (3 actions, 95 reqs)
        // `outcomes_api#destroy` is ActionNotFound
        .route("/api/v1/outcomes/{id}", ported(get(oa::show).put(oa::update).delete(super::chrome::routing_not_found_route)))
        // `outcomes#edit` is ActionNotFound
        .route("/courses/{course_id}/outcomes/{id}/edit", ported(get(super::chrome::routing_not_found_route)))
        .route("/accounts/{account_id}/outcomes/{id}/edit", ported(get(super::chrome::routing_not_found_route)))
        .route("/api/v1/courses/{course_id}/outcome_alignments", ported(get(oa::outcome_alignments)))
        // OutcomeImportsApiController (create + show + created_group_ids)
        .route("/api/v1/accounts/{account_id}/outcome_imports", ported(post(oi::account_create)))
        .route(
            "/api/v1/accounts/{account_id}/outcome_imports/group/{learning_outcome_group_id}",
            ported(post(oi::account_create_group)),
        )
        .route("/api/v1/courses/{course_id}/outcome_imports", ported(post(oi::course_create)))
        .route(
            "/api/v1/courses/{course_id}/outcome_imports/group/{learning_outcome_group_id}",
            ported(post(oi::course_create_group)),
        )
        .route("/api/v1/courses/{course_id}/outcome_imports/{id}", ported(get(oi::course_show)))
        .route("/api/v1/accounts/{account_id}/outcome_imports/{id}", ported(get(oi::account_show)))
        .route("/api/v1/accounts/{account_id}/outcome_imports/{id}/created_group_ids", ported(get(oi::account_created_group_ids)))
        .route("/api/v1/courses/{course_id}/outcome_imports/{id}/created_group_ids", ported(get(oi::course_created_group_ids)))
        // OutcomesAcademicBenchmarkImportApiController (3 actions, 57 reqs)
        .route("/api/v1/global/outcomes_import", ported(post(ab::create)))
        .route("/api/v1/global/outcomes_import/available", ported(get(ab::available)))
        .route("/api/v1/global/outcomes_import/migration_status/{migration_id}", ported(get(ab::migration_status)))
        // OutcomeProficiencyApiController (4 actions, 72 reqs)
        .route(
            "/api/v1/accounts/{account_id}/outcome_proficiency",
            ported(get(op::account_show).post(op::account_create)),
        )
        .route(
            "/api/v1/courses/{course_id}/outcome_proficiency",
            ported(get(op::course_show).post(op::course_create)),
        )
        // RubricsApiController (10 actions, 65 reqs) + RubricsController & RubricAssociationsController writes
        .route("/api/v1/courses/{course_id}/rubrics", ported(get(ra::course_index).post(rw::course_api_create)))
        .route("/api/v1/accounts/{account_id}/rubrics", ported(get(ra::account_index)))
        .route(
            "/api/v1/courses/{course_id}/rubrics/{id}",
            ported(get(ra::course_show).put(rw::course_api_update).delete(rw::course_api_destroy)),
        )
        .route("/api/v1/accounts/{account_id}/rubrics/{id}", ported(get(ra::account_show)))
        .route("/api/v1/courses/{course_id}/rubrics/{id}/used_locations", ported(get(ra::course_used_locations)))
        .route("/api/v1/accounts/{account_id}/rubrics/{id}/used_locations", ported(get(ra::account_used_locations)))
        .route("/api/v1/courses/{course_id}/rubrics/upload/{id}", ported(get(ra::course_upload_status)))
        .route("/api/v1/accounts/{account_id}/rubrics/upload/{id}", ported(get(ra::account_upload_status)))
        .route(
            "/api/v1/courses/{course_id}/rubrics/upload/{id}/rubrics",
            ported(get(rut::course_rubrics_by_import_id)),
        )
        .route(
            "/api/v1/accounts/{account_id}/rubrics/upload/{id}/rubrics",
            ported(get(rut::account_rubrics_by_import_id)),
        )
        .route("/api/v1/courses/{course_id}/rubrics/upload", ported(post(rut::course_upload)))
        .route("/api/v1/accounts/{account_id}/rubrics/upload", ported(post(rut::account_upload)))
        .route("/api/v1/rubrics/upload_template", ported(get(rut::upload_template)))
        .route("/api/v1/courses/{course_id}/rubrics/download_rubrics", ported(post(ra::course_download_rubrics)))
        .route("/api/v1/accounts/{account_id}/rubrics/download_rubrics", ported(post(ra::account_download_rubrics)))
        .route(
            "/courses/{course_id}/question_banks/{question_bank_id}/reorder",
            ported(post(rut::course_question_bank_reorder)),
        )
        .route(
            "/accounts/{account_id}/question_banks/{question_bank_id}/reorder",
            ported(post(rut::account_question_bank_reorder)),
        )
        .route(
            "/assessment_questions",
            ported(post(rut::root_assessment_questions_no_context)),
        )
        .route(
            "/assessment_questions/{id}",
            ported(
                put(rut::root_assessment_questions_no_context)
                    .patch(rut::root_assessment_questions_no_context)
                    .delete(rut::root_assessment_questions_no_context),
            ),
        )
        .route(
            "/courses/{course_id}/rubrics/llm_criteria",
            ported(post(rllm::llm_criteria)),
        )
        .route(
            "/courses/{course_id}/rubrics/llm_regenerate_criteria",
            ported(post(rllm::llm_regenerate_criteria)),
        )
        .route("/api/v1/courses/{course_id}/rubric_associations", ported(post(rw::course_api_assoc_create)))
        .route("/courses/{course_id}/rubric_associations", ported(post(rw::course_assoc_create)))
        .route("/accounts/{account_id}/rubric_associations", ported(post(rw::account_assoc_create)))
        .route("/users/{user_id}/rubric_associations", ported(post(rw::user_assoc_create)))
        .route(
            "/courses/{course_id}/rubric_associations/{id}",
            ported(
                put(rw::course_assoc_update)
                    .patch(rw::course_assoc_update)
                    .delete(rw::course_assoc_destroy),
            ),
        )
        .route(
            "/api/v1/courses/{course_id}/rubric_associations/{id}",
            ported(put(rw::course_api_assoc_update).delete(rw::course_assoc_destroy)),
        )
        .route(
            "/accounts/{account_id}/rubric_associations/{id}",
            ported(
                put(rw::account_assoc_update)
                    .patch(rw::account_assoc_update)
                    .delete(rw::account_assoc_destroy),
            ),
        )
        .route(
            "/users/{user_id}/rubric_associations/{id}",
            ported(
                put(rw::user_assoc_update)
                    .patch(rw::user_assoc_update)
                    .delete(rw::user_assoc_destroy),
            ),
        )
        // `/rubrics/...`: no context (`require_context` 404s; 4 GET routes lack controller actions)
        .route("/rubrics", ported(get(no_context::context_required).post(no_context::context_required)))
        .route("/rubrics/new", ported(get(no_context::action_not_found)))
        .route(
            "/rubrics/{id}",
            ported(
                get(no_context::context_required)
                    .put(no_context::context_required)
                    .patch(no_context::context_required)
                    .delete(no_context::context_required),
            ),
        )
        .route(
            "/rubrics/{rubric_id}/assessments",
            ported(get(no_context::action_not_found).post(no_context::context_required)),
        )
        .route("/rubrics/{rubric_id}/assessments/new", ported(get(no_context::action_not_found)))
        .route(
            "/rubrics/{rubric_id}/assessments/{id}",
            ported(
                get(no_context::action_not_found)
                    .put(no_context::context_required)
                    .patch(no_context::context_required)
                    .delete(no_context::context_required),
            ),
        )
        // LearningMasteryGradebookSettingsApiController & LmgbUserDetailsController (3 actions, 42 reqs)
        .route(
            "/api/v1/courses/{course_id}/learning_mastery_gradebook_settings",
            ported(get(lmgb::settings_show).put(lmgb::settings_update)),
        )
        .route("/api/v1/courses/{course_id}/users/{id}/lmgb_user_details", ported(get(lmgb::user_details)))
        // LiveAssessments::{Assessments,Results}Controller (4 actions, 14 reqs)
        .route(
            "/api/v1/courses/{course_id}/live_assessments",
            ported(get(la::assessments_index).post(la::assessments_create)),
        )
        .route(
            "/api/v1/courses/{course_id}/live_assessments/{assessment_id}/results",
            ported(get(la::results_index).post(la::results_create)),
        )
        // HTML pages & web writes: OutcomesController, OutcomeGroupsController & RubricsController
        .route("/courses/{course_id}/outcome_groups", ported(post(ohe::course_og_create)))
        .route("/accounts/{account_id}/outcome_groups", ported(post(ohe::account_og_create)))
        .route(
            "/courses/{course_id}/outcome_groups/{id}",
            ported(
                put(ohe::course_og_update)
                    .patch(ohe::course_og_update)
                    .delete(ohe::course_og_destroy),
            ),
        )
        .route(
            "/accounts/{account_id}/outcome_groups/{id}",
            ported(
                put(ohe::account_og_update)
                    .patch(ohe::account_og_update)
                    .delete(ohe::account_og_destroy),
            ),
        )
        .route(
            "/courses/{course_id}/outcomes",
            ported(get(html::course_outcomes_index).post(ohe::course_outcome_create)),
        )
        .route(
            "/accounts/{account_id}/outcomes",
            ported(get(html::account_outcomes_index).post(ohe::account_outcome_create)),
        )
        .route("/courses/{course_id}/outcomes/list", ported(get(ohe::course_outcome_list)))
        .route("/accounts/{account_id}/outcomes/list", ported(get(ohe::account_outcome_list)))
        .route("/courses/{course_id}/outcomes/add_outcome", ported(post(ohe::course_add_outcome)))
        .route("/accounts/{account_id}/outcomes/add_outcome", ported(post(ohe::account_add_outcome)))
        .route("/courses/{course_id}/outcomes/users/{user_id}", ported(get(html::course_user_outcome_results)))
        .route("/accounts/{account_id}/outcomes/users/{user_id}", ported(get(ohe::account_user_outcome_results)))
        .route("/users/{user_id}/outcomes", ported(get(ohe::user_outcomes)))
        .route(
            "/courses/{course_id}/outcomes/{id}",
            ported(
                get(html::course_outcomes_show)
                    .put(ohe::course_outcome_update)
                    .patch(ohe::course_outcome_update)
                    .delete(ohe::course_outcome_destroy),
            ),
        )
        .route(
            "/accounts/{account_id}/outcomes/{id}",
            ported(
                get(ohe::account_outcomes_show)
                    .put(ohe::account_outcome_update)
                    .patch(ohe::account_outcome_update)
                    .delete(ohe::account_outcome_destroy),
            ),
        )
        .route("/courses/{course_id}/outcomes/{outcome_id}/details", ported(get(ohe::course_outcome_details)))
        .route("/accounts/{account_id}/outcomes/{outcome_id}/details", ported(get(ohe::account_outcome_details)))
        .route("/courses/{course_id}/outcomes/{outcome_id}/results", ported(get(ohe::course_outcome_results)))
        .route("/accounts/{account_id}/outcomes/{outcome_id}/results", ported(get(ohe::account_outcome_results)))
        .route(
            "/courses/{course_id}/outcomes/{outcome_id}/results/{id}",
            ported(get(ohe::course_outcome_result_redirect)),
        )
        .route(
            "/accounts/{account_id}/outcomes/{outcome_id}/results/{id}",
            ported(get(ohe::account_outcome_result_redirect)),
        )
        .route("/courses/{course_id}/outcomes/{outcome_id}/alignments", ported(post(ohe::course_outcome_align)))
        .route("/accounts/{account_id}/outcomes/{outcome_id}/alignments", ported(post(ohe::account_outcome_align)))
        .route(
            "/courses/{course_id}/outcomes/{outcome_id}/alignments/{id}",
            ported(get(ohe::course_alignment_redirect).delete(ohe::course_remove_alignment)),
        )
        .route(
            "/accounts/{account_id}/outcomes/{outcome_id}/alignments/{id}",
            ported(get(ohe::account_alignment_redirect).delete(ohe::account_remove_alignment)),
        )
        .route(
            "/courses/{course_id}/rubrics",
            ported(get(html::course_rubrics_index).post(rw::course_create)),
        )
        .route(
            "/courses/{course_id}/rubrics/",
            ported(get(html::course_rubrics_index).post(rw::course_create)),
        )
        .route(
            "/accounts/{account_id}/rubrics",
            ported(get(html::account_rubrics_index).post(rw::account_create)),
        )
        .route(
            "/accounts/{account_id}/rubrics/",
            ported(get(html::account_rubrics_index).post(rw::account_create)),
        )
        .route(
            "/courses/{course_id}/rubrics/{id}",
            ported(
                get(html::course_rubrics_show)
                    .post(rw::course_method_override)
                    .put(rw::course_update)
                    .patch(rw::course_update)
                    .delete(rw::course_destroy),
            ),
        )
        .route(
            "/accounts/{account_id}/rubrics/{id}",
            ported(
                get(html::account_rubrics_show)
                    .post(rw::account_method_override)
                    .put(rw::account_update)
                    .patch(rw::account_update)
                    .delete(rw::account_destroy),
            ),
        )
        .route(
            "/users/{user_id}/rubrics",
            ported(get(html::user_rubrics_index).post(rw::user_create)),
        )
        .route(
            "/users/{user_id}/rubrics/",
            ported(get(html::user_rubrics_index).post(rw::user_create)),
        )
        .route(
            "/users/{user_id}/rubrics/{id}",
            ported(
                get(html::user_rubrics_show)
                    .post(rw::user_method_override)
                    .put(rw::user_update)
                    .patch(rw::user_update)
                    .delete(rw::user_destroy),
            ),
        )
}
