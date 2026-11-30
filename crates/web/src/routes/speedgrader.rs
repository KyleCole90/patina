//! Route group `speedgrader`:
//! - `gradebooks#speed_grader` (HTML + `.json`)
//! - `gradebooks#speed_grader_settings`
//! - `provisional_grades#{status,select,bulk_select,publish}`
//! - `anonymous_provisional_grades#status`
//! - `moderation_set#{index,create}`
//! - `rubric_assessments#create`

pub(crate) mod common;
pub(crate) mod json;
mod moderation;
pub(crate) mod page;
mod rubric_assessments;
mod settings;

// Legacy `Submission#as_json` pieces, shared with `submissions#update` (web).
pub(crate) use json::submission_word_count_pub as submission_word_count;
pub(crate) use rubric_assessments::{format_points_grade, submission_attrs_map};

use axum::Router;
use axum::routing::{get, post, put};

use super::ported;
use crate::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        // SpeedGrader page (HTML + Accept: application/json) and .json
        .route(
            "/courses/{course_id}/gradebook/speed_grader",
            ported(get(page::speed_grader_route)),
        )
        .route(
            "/courses/{course_id}/gradebook/speed_grader.json",
            ported(get(json::speed_grader_json_route)),
        )
        // SpeedGrader settings
        .route(
            "/courses/{course_id}/gradebook/speed_grader_settings",
            ported(post(settings::speed_grader_settings)),
        )
        // Rubric assessments
        .route(
            "/courses/{course_id}/rubric_associations/{rubric_association_id}/assessments",
            ported(post(rubric_assessments::create_rubric_assessment)),
        )
        // Provisional Grades API
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/provisional_grades/status",
            ported(get(moderation::provisional_status)),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/provisional_grades/{provisional_grade_id}/select",
            ported(
                put(moderation::select_provisional_grade)
                    .post(moderation::select_provisional_grade_override),
            ),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/provisional_grades/bulk_select",
            ported(put(moderation::bulk_select_provisional_grades)),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/provisional_grades/publish",
            ported(post(moderation::publish_provisional_grades)),
        )
        // Anonymous Provisional Grades API
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/anonymous_provisional_grades/status",
            ported(get(moderation::anonymous_provisional_status)),
        )
        // Moderation Set API
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/moderated_students",
            ported(get(moderation::moderation_set_index).post(moderation::moderation_set_create)),
        )
}
