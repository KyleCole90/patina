//! Rails routes whose controller has no such action (`resources` generates
//! `edit`/`new`/`update`... the controller never defines). Rails raises
//! `AbstractController::ActionNotFound` before any callback runs, and the
//! exceptions app renders the same 404 page as for a path no route matches.
//! Paths another group registers get bare method routes (axum merges them
//! into that group's `ported` router); new paths are `ported` so their
//! other verbs still go to Rails.

use super::chrome::routing_not_found_route as nf;
use super::ported;
use crate::AppState;
use axum::Router;
use axum::routing::{delete, get, patch, post};

pub fn routes() -> Router<AppState> {
    Router::new()
        // accounts#create
        .route("/accounts", post(nf))
        // accounts#destroy
        .route("/accounts/{account_id}", delete(nf))
        // alerts#index
        .route("/accounts/{account_id}/alerts", get(nf))
        // alerts#new
        .route("/accounts/{account_id}/alerts/new", ported(get(nf)))
        // alerts#show
        .route("/accounts/{account_id}/alerts/{id}", get(nf))
        // alerts#edit
        .route("/accounts/{account_id}/alerts/{id}/edit", ported(get(nf)))
        // announcements#create
        .route("/accounts/{account_id}/announcements", post(nf))
        // announcements#destroy, announcements#update
        .route("/accounts/{account_id}/announcements/{id}", delete(nf).patch(nf).put(nf))
        // announcements#edit
        .route("/accounts/{account_id}/announcements/{id}/edit", ported(get(nf)))
        // calendar_events#index
        .route("/accounts/{account_id}/calendar_events", get(nf))
        // external_tools#new
        .route("/accounts/{account_id}/external_tools/new", ported(get(nf)))
        // external_tools#edit
        .route("/accounts/{account_id}/external_tools/{id}/edit", ported(get(nf)))
        // files#create
        .route("/accounts/{account_id}/files", post(nf))
        // folders#edit
        .route("/accounts/{account_id}/folders/{id}/edit", ported(get(nf)))
        // assessment_questions#index
        .route("/accounts/{account_id}/question_banks/{question_bank_id}/assessment_questions", get(nf))
        // assessment_questions#new
        .route("/accounts/{account_id}/question_banks/{question_bank_id}/assessment_questions/new", ported(get(nf)))
        // assessment_questions#show
        .route("/accounts/{account_id}/question_banks/{question_bank_id}/assessment_questions/{id}", get(nf))
        // assessment_questions#edit
        .route("/accounts/{account_id}/question_banks/{question_bank_id}/assessment_questions/{id}/edit", ported(get(nf)))
        // accounts#edit
        .route("/accounts/{id}/edit", ported(get(nf)))
        // assessment_questions#index
        .route("/assessment_questions", get(nf))
        // assessment_questions#new
        .route("/assessment_questions/new", ported(get(nf)))
        // files#create
        .route("/assessment_questions/{assessment_question_id}/files", ported(post(nf)))
        // assessment_questions#show
        .route("/assessment_questions/{id}", get(nf))
        // assessment_questions#edit
        .route("/assessment_questions/{id}/edit", ported(get(nf)))
        // communication_channels#new
        .route("/communication_channels/new", ported(get(nf)))
        // communication_channels#show, communication_channels#update
        .route("/communication_channels/{id}", get(nf).patch(nf).put(nf))
        // communication_channels#edit
        .route("/communication_channels/{id}/edit", ported(get(nf)))
        // alerts#index
        .route("/courses/{course_id}/alerts", get(nf))
        // alerts#new
        .route("/courses/{course_id}/alerts/new", ported(get(nf)))
        // alerts#show
        .route("/courses/{course_id}/alerts/{id}", get(nf))
        // alerts#edit
        .route("/courses/{course_id}/alerts/{id}/edit", ported(get(nf)))
        // announcements#create
        .route("/courses/{course_id}/announcements", post(nf))
        // announcements#destroy, announcements#update
        .route("/courses/{course_id}/announcements/{id}", delete(nf).patch(nf).put(nf))
        // announcements#edit
        .route("/courses/{course_id}/announcements/{id}/edit", ported(get(nf)))
        // assignment_groups#edit
        .route("/courses/{course_id}/assignment_groups/{id}/edit", ported(get(nf)))
        // assignments#update
        .route("/courses/{course_id}/assignments/{assignment_id}", patch(nf).put(nf))
        // calendar_events#index
        .route("/courses/{course_id}/calendar_events", get(nf))
        // collaborations#edit
        .route("/courses/{course_id}/collaborations/{id}/edit", ported(get(nf)))
        // conferences#edit
        .route("/courses/{course_id}/conferences/{id}/edit", ported(get(nf)))
        // discussion_entries#index
        .route("/courses/{course_id}/discussion_entries", get(nf))
        // discussion_entries#edit
        .route("/courses/{course_id}/discussion_entries/{id}/edit", ported(get(nf)))
        // external_tools#edit
        .route("/courses/{course_id}/external_tools/{id}/edit", ported(get(nf)))
        // files#create
        .route("/courses/{course_id}/files", post(nf))
        // folders#edit
        .route("/courses/{course_id}/folders/{id}/edit", ported(get(nf)))
        // gradebooks#create, gradebooks#destroy, gradebooks#update
        .route("/courses/{course_id}/gradebook", delete(nf).patch(nf).post(nf).put(nf))
        // gradebooks#edit
        .route("/courses/{course_id}/gradebook/edit", ported(get(nf)))
        // gradebooks#new
        .route("/courses/{course_id}/gradebook/new", ported(get(nf)))
        // gradebook_uploads#destroy, gradebook_uploads#update
        .route("/courses/{course_id}/gradebook_upload", delete(nf).patch(nf).put(nf))
        // gradebook_uploads#edit
        .route("/courses/{course_id}/gradebook_upload/edit", ported(get(nf)))
        // gradebook_uploads#destroy, gradebook_uploads#update
        .route("/courses/{course_id}/gradebook_uploads/{id}", delete(nf).patch(nf).put(nf))
        // gradebook_uploads#edit
        .route("/courses/{course_id}/gradebook_uploads/{id}/edit", ported(get(nf)))
        // context_modules#edit
        .route("/courses/{course_id}/modules/{id}/edit", ported(get(nf)))
        // assessment_questions#index
        .route("/courses/{course_id}/question_banks/{question_bank_id}/assessment_questions", get(nf))
        // assessment_questions#new
        .route("/courses/{course_id}/question_banks/{question_bank_id}/assessment_questions/new", ported(get(nf)))
        // assessment_questions#show
        .route("/courses/{course_id}/question_banks/{question_bank_id}/assessment_questions/{id}", get(nf))
        // assessment_questions#edit
        .route("/courses/{course_id}/question_banks/{question_bank_id}/assessment_questions/{id}/edit", ported(get(nf)))
        // courses#edit
        .route("/courses/{id}/edit", ported(get(nf)))
        // content_exports#update
        .route("/dashboard/data_exports/{id}", patch(nf).put(nf))
        // content_exports#edit
        .route("/dashboard/data_exports/{id}/edit", ported(get(nf)))
        // eportfolio_categories#edit
        .route("/eportfolios/{eportfolio_id}/categories/{id}/edit", ported(get(nf)))
        // files#create
        .route("/files", post(nf))
        // files#edit
        .route("/files/{id}/edit", ported(get(nf)))
        // group_categories#edit
        .route("/group_categories/{id}/edit", ported(get(nf)))
        // announcements#create
        .route("/groups/{group_id}/announcements", post(nf))
        // announcements#destroy, announcements#update
        .route("/groups/{group_id}/announcements/{id}", delete(nf).patch(nf).put(nf))
        // announcements#edit
        .route("/groups/{group_id}/announcements/{id}/edit", ported(get(nf)))
        // calendar_events#index
        .route("/groups/{group_id}/calendar_events", get(nf))
        // collaborations#edit
        .route("/groups/{group_id}/collaborations/{id}/edit", ported(get(nf)))
        // conferences#edit
        .route("/groups/{group_id}/conferences/{id}/edit", ported(get(nf)))
        // discussion_entries#index
        .route("/groups/{group_id}/discussion_entries", get(nf))
        // discussion_entries#edit
        .route("/groups/{group_id}/discussion_entries/{id}/edit", ported(get(nf)))
        // external_tools#edit
        .route("/groups/{group_id}/external_tools/{id}/edit", ported(get(nf)))
        // files#create
        .route("/groups/{group_id}/files", post(nf))
        // folders#edit
        .route("/groups/{group_id}/folders/{id}/edit", ported(get(nf)))
        // groups#edit
        .route("/groups/{id}/edit", ported(get(nf)))
        // files#create
        .route("/quizzes/quiz_submissions/{quiz_submission_id}/files", ported(post(nf)))
        // calendar_events#index
        .route("/users/{user_id}/calendar_events", get(nf))
        // files#create
        .route("/users/{user_id}/files", post(nf))
        // folders#edit
        .route("/users/{user_id}/folders/{id}/edit", ported(get(nf)))
}
