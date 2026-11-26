//! Route group `quizzes`: classic quizzes, question groups, quiz questions,
//! quiz submissions, quiz submission questions, events, statistics, reports,
//! extensions, IP filters, assignment overrides, and quiz HTML pages.

mod answer_serializers;
pub mod common;
mod edit_page;
mod extra_pages;
pub mod grader;
mod groups_questions_api;
mod history_page;
mod index_page;
mod overrides_api;
mod questions_crud;
pub mod quizzes_api;
mod show_page;
mod stats_reports_api;
mod submissions_api;
mod take_page;
mod web_mutations;

use axum::Router;
use axum::routing::{get, post, put};

use super::ported;
use crate::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        // Quiz Assignment Overrides (Classic + New Quizzes)
        .route(
            "/api/v1/courses/{course_id}/quizzes/assignment_overrides",
            ported(get(overrides_api::classic_overrides_index)),
        )
        .route(
            "/api/v1/courses/{course_id}/quizzes/assignment_overrides.json",
            ported(get(overrides_api::classic_overrides_index)),
        )
        .route(
            "/api/v1/courses/{course_id}/new_quizzes/assignment_overrides",
            ported(get(overrides_api::new_quizzes_overrides_index)),
        )
        .route(
            "/api/v1/courses/{course_id}/new_quizzes/assignment_overrides.json",
            ported(get(overrides_api::new_quizzes_overrides_index)),
        )
        // Quizzes Next / All Quizzes API
        .route(
            "/api/v1/courses/{course_id}/all_quizzes",
            ported(get(overrides_api::all_quizzes_index)),
        )
        .route(
            "/api/v1/courses/{course_id}/all_quizzes.json",
            ported(get(overrides_api::all_quizzes_index)),
        )
        // Quizzes API (also hosts `PUT` new_quizzes_selection_update from `courses`)
        .route(
            "/api/v1/courses/{course_id}/quizzes",
            ported(
                get(quizzes_api::index)
                    .post(quizzes_api::create)
                    .put(super::courses::new_quizzes_selection_update),
            ),
        )
        .route(
            "/api/v1/courses/{course_id}/quizzes.json",
            ported(
                get(quizzes_api::index)
                    .post(quizzes_api::create)
                    .put(super::courses::new_quizzes_selection_update),
            ),
        )
        .route(
            "/api/v1/courses/{course_id}/quizzes/{id}",
            ported(
                get(quizzes_api::show)
                    .put(quizzes_api::update)
                    .delete(quizzes_api::destroy),
            ),
        )
        .route(
            "/api/v1/courses/{course_id}/quizzes/{id}/reorder",
            ported(post(quizzes_api::reorder)),
        )
        .route(
            "/api/v1/courses/{course_id}/quizzes/{id}/validate_access_code",
            ported(post(quizzes_api::validate_access_code)),
        )
        // Quiz IP Filters
        .route(
            "/api/v1/courses/{course_id}/quizzes/{quiz_id}/ip_filters",
            ported(get(quizzes_api::ip_filters_index)),
        )
        .route(
            "/api/v1/courses/{course_id}/quizzes/{quiz_id}/ip_filters.json",
            ported(get(quizzes_api::ip_filters_index)),
        )
        // Quiz Groups (API + HTML JSON endpoints)
        .route(
            "/api/v1/courses/{course_id}/quizzes/{quiz_id}/groups",
            ported(
                get(groups_questions_api::groups_index).post(groups_questions_api::groups_create),
            ),
        )
        .route(
            "/api/v1/courses/{course_id}/quizzes/{quiz_id}/groups.json",
            ported(
                get(groups_questions_api::groups_index).post(groups_questions_api::groups_create),
            ),
        )
        .route(
            "/api/v1/courses/{course_id}/quizzes/{quiz_id}/groups/{id}",
            ported(
                get(groups_questions_api::groups_show)
                    .put(groups_questions_api::groups_update)
                    .delete(groups_questions_api::groups_destroy),
            ),
        )
        .route(
            "/api/v1/courses/{course_id}/quizzes/{quiz_id}/groups/{id}/reorder",
            ported(post(groups_questions_api::groups_reorder)),
        )
        .route(
            "/courses/{course_id}/quizzes/{quiz_id}/groups",
            ported(post(groups_questions_api::groups_create)),
        )
        .route(
            "/courses/{course_id}/quizzes/{quiz_id}/groups/{id}",
            ported(
                put(groups_questions_api::groups_update).post(groups_questions_api::groups_post_item),
            ),
        )
        .route(
            "/courses/{course_id}/quizzes/{quiz_id}/questions",
            ported(post(questions_crud::web_questions_create)),
        )
        .route(
            "/courses/{course_id}/quizzes/{quiz_id}/questions/{id}",
            ported(
                get(groups_questions_api::web_questions_show)
                    .put(questions_crud::web_questions_update)
                    .post(questions_crud::web_questions_post_item)
                    .delete(groups_questions_api::questions_destroy),
            ),
        )
        // Quiz Questions
        .route(
            "/api/v1/courses/{course_id}/quizzes/{quiz_id}/questions",
            ported(
                get(groups_questions_api::questions_index).post(questions_crud::questions_create),
            ),
        )
        .route(
            "/api/v1/courses/{course_id}/quizzes/{quiz_id}/questions.json",
            ported(
                get(groups_questions_api::questions_index).post(questions_crud::questions_create),
            ),
        )
        .route(
            "/api/v1/courses/{course_id}/quizzes/{quiz_id}/questions/{id}",
            ported(
                get(groups_questions_api::questions_show)
                    .put(questions_crud::questions_update)
                    .delete(groups_questions_api::questions_destroy),
            ),
        )
        // Quiz Submission Events
        .route(
            "/api/v1/courses/{course_id}/quizzes/{quiz_id}/submissions/{id}/events",
            ported(
                get(submissions_api::events_index).post(submissions_api::events_create),
            ),
        )
        .route(
            "/api/v1/courses/{course_id}/quizzes/{quiz_id}/submissions/{id}/events.json",
            ported(
                get(submissions_api::events_index).post(submissions_api::events_create),
            ),
        )
        .route(
            "/api/v1/courses/{course_id}/quizzes/{quiz_id}/submissions/self/files",
            ported(post(extra_pages::submission_files_create)),
        )
        .route(
            "/api/v1/courses/{course_id}/quizzes/{quiz_id}/submissions/self/files.json",
            ported(post(extra_pages::submission_files_create)),
        )
        // Quiz Submissions API
        .route(
            "/api/v1/courses/{course_id}/quizzes/{quiz_id}/submissions",
            ported(
                get(submissions_api::submissions_index).post(submissions_api::submissions_create),
            ),
        )
        .route(
            "/api/v1/courses/{course_id}/quizzes/{quiz_id}/submissions.json",
            ported(
                get(submissions_api::submissions_index).post(submissions_api::submissions_create),
            ),
        )
        .route(
            "/api/v1/courses/{course_id}/quizzes/{quiz_id}/submission",
            ported(get(submissions_api::submission_self)),
        )
        .route(
            "/api/v1/courses/{course_id}/quizzes/{quiz_id}/submission.json",
            ported(get(submissions_api::submission_self)),
        )
        .route(
            "/api/v1/courses/{course_id}/quizzes/{quiz_id}/submissions/{id}",
            ported(get(submissions_api::submissions_show)),
        )
        .route(
            "/api/v1/courses/{course_id}/quizzes/{quiz_id}/submissions/{id}/time",
            ported(get(submissions_api::submissions_time)),
        )
        .route(
            "/api/v1/courses/{course_id}/quizzes/{quiz_id}/submissions/{id}/complete",
            ported(post(submissions_api::submissions_complete)),
        )
        // Quiz Extensions
        .route(
            "/api/v1/courses/{course_id}/quizzes/{quiz_id}/extensions",
            ported(post(submissions_api::quiz_extensions_create)),
        )
        .route(
            "/api/v1/courses/{course_id}/quizzes/{quiz_id}/extensions.json",
            ported(post(submissions_api::quiz_extensions_create)),
        )
        .route(
            "/api/v1/courses/{course_id}/quiz_extensions",
            ported(post(submissions_api::course_quiz_extensions_create)),
        )
        .route(
            "/api/v1/courses/{course_id}/quiz_extensions.json",
            ported(post(submissions_api::course_quiz_extensions_create)),
        )
        // Quiz Submission Questions
        .route(
            "/api/v1/quiz_submissions/{quiz_submission_id}/questions",
            ported(
                get(submissions_api::submission_questions_index)
                    .post(submissions_api::submission_questions_answer),
            ),
        )
        .route(
            "/api/v1/quiz_submissions/{quiz_submission_id}/questions.json",
            ported(
                get(submissions_api::submission_questions_index)
                    .post(submissions_api::submission_questions_answer),
            ),
        )
        .route(
            "/api/v1/quiz_submissions/{quiz_submission_id}/questions/{id}/formatted_answer",
            ported(get(submissions_api::submission_questions_formatted_answer)),
        )
        .route(
            "/api/v1/quiz_submissions/{quiz_submission_id}/questions/{id}/flag",
            ported(put(submissions_api::submission_questions_flag)),
        )
        .route(
            "/api/v1/quiz_submissions/{quiz_submission_id}/questions/{id}/unflag",
            ported(put(submissions_api::submission_questions_unflag)),
        )
        // Quiz Reports
        .route(
            "/api/v1/courses/{course_id}/quizzes/{quiz_id}/reports",
            ported(
                get(stats_reports_api::reports_index).post(stats_reports_api::reports_create),
            ),
        )
        .route(
            "/api/v1/courses/{course_id}/quizzes/{quiz_id}/reports.json",
            ported(
                get(stats_reports_api::reports_index).post(stats_reports_api::reports_create),
            ),
        )
        .route(
            "/api/v1/courses/{course_id}/quizzes/{quiz_id}/reports/{id}",
            ported(
                get(stats_reports_api::reports_show).delete(stats_reports_api::reports_abort),
            ),
        )
        // Quiz Statistics
        .route(
            "/api/v1/courses/{course_id}/quizzes/{quiz_id}/statistics",
            ported(get(stats_reports_api::statistics_index)),
        )
        .route(
            "/api/v1/courses/{course_id}/quizzes/{quiz_id}/statistics.json",
            ported(get(stats_reports_api::statistics_index)),
        )
        // Outstanding Quiz Submissions
        .route(
            "/api/v1/courses/{course_id}/quizzes/{quiz_id}/outstanding_quiz_submissions",
            ported(
                get(stats_reports_api::outstanding_index)
                    .post(stats_reports_api::outstanding_grade),
            ),
        )
        .route(
            "/api/v1/courses/{course_id}/quizzes/{quiz_id}/outstanding_quiz_submissions.json",
            ported(
                get(stats_reports_api::outstanding_index)
                    .post(stats_reports_api::outstanding_grade),
            ),
        )
        // Quiz Submission Users
        .route(
            "/api/v1/courses/{course_id}/quizzes/{quiz_id}/submission_users",
            ported(get(stats_reports_api::submission_users_index)),
        )
        .route(
            "/api/v1/courses/{course_id}/quizzes/{quiz_id}/submission_users.json",
            ported(get(stats_reports_api::submission_users_index)),
        )
        // HTML Pages & Web Actions (`Quizzes::QuizzesController`)
        .route(
            "/courses/{course_id}/quizzes",
            ported(get(index_page::quizzes_index)),
        )
        .route(
            "/courses/{course_id}/quizzes/",
            ported(get(index_page::quizzes_index)),
        )
        .route(
            "/courses/{course_id}/quizzes/new",
            ported(post(index_page::quizzes_new)),
        )
        .route(
            "/courses/{course_id}/quizzes/{id}",
            ported(get(show_page::quizzes_show).delete(index_page::quizzes_web_destroy)),
        )
        .route(
            "/courses/{course_id}/quizzes/{id}/",
            ported(get(show_page::quizzes_show)),
        )
        .route(
            "/courses/{course_id}/quizzes/{id}/edit",
            ported(get(edit_page::quizzes_edit)),
        )
        .route(
            "/courses/{course_id}/quizzes/{id}/history",
            ported(get(history_page::quizzes_history_page)),
        )
        .route(
            "/courses/{course_id}/quizzes/{id}/statistics",
            ported(get(extra_pages::quizzes_statistics_page)),
        )
        .route(
            "/courses/{course_id}/quizzes/{id}/take",
            ported(get(take_page::quizzes_take_get).post(take_page::quizzes_take_post)),
        )
        .route(
            "/courses/{course_id}/quizzes/{id}/take/questions/{question_id}",
            ported(get(take_page::quizzes_take_question_get)),
        )
        .route(
            "/courses/{course_id}/quizzes/{id}/submission_versions",
            ported(get(show_page::submission_versions)),
        )
        .route(
            "/courses/{course_id}/quizzes/{quiz_id}/submissions/backup",
            ported(put(web_mutations::backup).post(web_mutations::backup)),
        )
        .route(
            "/courses/{course_id}/quizzes/{quiz_id}/submissions/{id}",
            ported(get(submissions_api::web_submission_show)),
        )
        .route(
            "/courses/{course_id}/quizzes/{quiz_id}/submissions/{id}/log",
            ported(get(show_page::submission_events_log)),
        )
        .route(
            "/courses/{course_id}/quizzes/{quiz_id}/submissions/{id}/record_answer",
            ported(
                post(web_mutations::record_answer_post).get(web_mutations::record_answer_get),
            ),
        )
}
