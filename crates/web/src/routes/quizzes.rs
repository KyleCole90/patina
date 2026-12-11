//! Route group `quizzes`: classic quizzes, question groups, quiz questions,
//! quiz submissions, quiz submission questions, events, statistics, reports,
//! extensions, IP filters, assignment overrides, and quiz HTML pages.

mod ams_page;
mod answer_serializers;
mod classic_writes;
pub mod common;
mod edit_page;
mod extra_pages;
pub mod grader;
mod groups_questions_api;
mod history_page;
mod index_page;
mod module_action;
mod new_quizzes;
mod not_found;
mod overrides_api;
pub(crate) use overrides_api::new_quiz_json_by_id;
mod question_banks;
mod question_banks_api;
mod questions_crud;
mod score_updates;
pub mod quizzes_api;
mod show_page;
mod statistics;
mod stats_reports_api;
mod submissions_api;
mod submit;
mod tail_pages;
mod take_page;
mod web_mutations;

use axum::Router;
use axum::routing::{get, post, put};

use super::chrome::routing_not_found_route as nf;
use super::ported;
use crate::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        // KaTeX's relative font URLs, resolved against a quiz or page path
        // the math renders on: no route, so Rails' routing 404
        .route(
            "/courses/{course_id}/quizzes/{quiz_id}/fonts/{font}",
            ported(get(super::chrome::routing_not_found_route)),
        )
        .route(
            "/courses/{course_id}/pages/{id}/fonts/{font}",
            ported(get(super::chrome::routing_not_found_route)),
        )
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
            ported(get(web_groups_index).post(groups_questions_api::groups_create)),
        )
        .route(
            "/courses/{course_id}/quizzes/{quiz_id}/groups/{id}",
            ported(
                put(web_groups_update)
                    .post(groups_questions_api::groups_post_item)
                    .get(web_groups_show)
                    .patch(web_groups_update)
                    .delete(web_groups_destroy),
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
                    .put(web_questions_update)
                    .patch(web_questions_update)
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
            ported(get(submissions_api::submissions_show).put(score_updates::update_api)),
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
        // Question banks API (`assessment_question_banks`)
        .route("/api/v1/question_banks", ported(get(question_banks_api::index)))
        .route("/api/v1/question_banks.json", ported(get(question_banks_api::index)))
        .route("/api/v1/question_banks/{id}/questions.json", ported(get(question_banks_api::questions)))
        .route("/api/v1/question_banks/{id}", ported(get(question_banks_api::show)))
        .route("/api/v1/question_banks/{id}/questions", ported(get(question_banks_api::questions)))
        .route(
            "/api/v1/quiz_submissions/{quiz_submission_id}/questions/{id}",
            ported(get(super::chrome::action_not_found_route)),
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
            "/api/v1/courses/{course_id}/quizzes/{quiz_id}/submission_users/message",
            ported(post(stats_reports_api::submission_users_message)),
        )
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
            ported(
                get(index_page::quizzes_index).post(classic_writes::classic_quizzes_create),
            ),
        )
        .route("/courses/{course_id}/quizzes/{quiz_id}/groups/{id}/reorder", ported(post(web_groups_reorder)))
        // AMS client routes: `get "take/*path" => "quizzes/quizzes#index"` and friends
        .route("/courses/{course_id}/activity_builder/{*path}", ported(get(quizzes_index_glob)))
        .route("/courses/{course_id}/take/{*path}", ported(get(quizzes_index_glob)))
        .route("/courses/{course_id}/reports/{*path}", ported(get(quizzes_index_glob)))
        .route("/courses/{course_id}/submission-confirmation/{*path}", ported(get(quizzes_index_glob)))
        .route("/courses/{course_id}/submission-screen/{*path}", ported(get(quizzes_index_glob)))
        .route(
            "/courses/{course_id}/quizzes/",
            ported(get(index_page::quizzes_index)),
        )
        .route(
            "/courses/{course_id}/quizzes/new",
            ported(post(index_page::quizzes_new)),
        )
        .route(
            "/courses/{course_id}/quizzes/publish",
            ported(post(classic_writes::classic_quizzes_publish)),
        )
        .route(
            "/courses/{course_id}/quizzes/unpublish",
            ported(post(classic_writes::classic_quizzes_unpublish)),
        )
        .route(
            "/courses/{course_id}/quizzes/{id}",
            ported(
                get(show_page::quizzes_show)
                    .post(classic_writes::classic_quizzes_post_item)
                    .put(web_quizzes_update)
                    .patch(web_quizzes_update)
                    .delete(index_page::quizzes_web_destroy),
            ),
        )
        .route(
            "/courses/{course_id}/quizzes/{quiz_id}/extensions/{user_id}",
            ported(post(classic_writes::classic_extensions_create)),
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
            "/courses/{course_id}/quizzes/{id}/managed_quiz_data",
            ported(get(stats_reports_api::managed_quiz_data)),
        )
        .route(
            "/courses/{course_id}/quizzes/{id}/moderate",
            ported(get(extra_pages::quizzes_moderate)),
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
            "/courses/{course_id}/quizzes/{id}/lockdown_browser_required",
            ported(get(tail_pages::lockdown_browser_required)),
        )
        .route(
            "/courses/{course_id}/quizzes/{id}/read_only",
            ported(get(tail_pages::read_only)),
        )
        .route(
            "/courses/{course_id}/quizzes/{id}/submission_html",
            ported(get(tail_pages::submission_html)),
        )
        .route(
            "/courses/{course_id}/quizzes/{quiz_id}/submissions",
            ported(post(submit::create_web).get(tail_pages::quiz_submissions_index)),
        )
        // Rails routes a trailing slash the same (quiz_submissions_spec posts to one)
        .route(
            "/courses/{course_id}/quizzes/{quiz_id}/submissions/",
            ported(post(submit::create_web).get(tail_pages::quiz_submissions_index)),
        )
        .route(
            "/courses/{course_id}/quizzes/{quiz_id}/submissions/backup",
            ported(put(web_mutations::backup).post(web_mutations::backup)),
        )
        .route(
            "/courses/{course_id}/quizzes/{quiz_id}/submissions/{id}",
            ported(
                get(submissions_api::web_submission_show)
                    .put(score_updates::update_web)
                    .patch(web_quiz_submission_patch)
                    .post(score_updates::update_web)
                    .delete(nf),
            ),
        )
        // `resources :events, path: "log(/*full_path)"` defines only `index`; the
        // other verbs raise `ActionNotFound` (the router's 404 page)
        .route(
            "/courses/{course_id}/quizzes/{quiz_id}/submissions/{id}/log",
            ported(get(show_page::submission_events_log).post(nf)),
        )
        .route(
            "/courses/{course_id}/quizzes/{quiz_id}/submissions/{id}/log/{*full_path}",
            ported(get(submission_events_log_glob).post(nf).put(nf).patch(nf).delete(nf)),
        )
        // quiz_submissions#edit and #destroy have no action
        .route("/courses/{course_id}/quizzes/{quiz_id}/submissions/{id}/edit", ported(get(nf)))
        .route(
            "/courses/{course_id}/quizzes/{quiz_id}/submissions/{id}/record_answer",
            ported(
                post(web_mutations::record_answer_post).get(web_mutations::record_answer_get),
            ),
        )
        // Question Banks & Assessment Questions
        .route(
            "/courses/{course_id}/question_banks",
            ported(
                get(question_banks::course_banks_index)
                    .post(question_banks::course_banks_create),
            ),
        )
        .route(
            "/accounts/{account_id}/question_banks",
            ported(
                get(question_banks::account_banks_index)
                    .post(question_banks::account_banks_create),
            ),
        )
        .route(
            "/users/{user_id}/question_banks",
            ported(get(question_banks::user_banks_index)),
        )
        .route(
            "/courses/{course_id}/question_banks/{question_bank_id}",
            ported(
                get(question_banks::course_bank_show)
                    .put(question_banks::course_bank_put)
                    .patch(question_banks::course_bank_put)
                    .delete(question_banks::course_bank_delete)
                    .post(question_banks::course_bank_post_item),
            ),
        )
        .route(
            "/accounts/{account_id}/question_banks/{question_bank_id}",
            ported(
                get(question_banks::account_bank_show)
                    .put(question_banks::account_bank_put)
                    .patch(question_banks::account_bank_put)
                    .delete(question_banks::account_bank_delete)
                    .post(question_banks::account_bank_post_item),
            ),
        )
        .route(
            "/courses/{course_id}/question_banks/{question_bank_id}/edit",
            ported(get(not_found::question_banks_action_not_found)),
        )
        .route(
            "/accounts/{account_id}/question_banks/{question_bank_id}/edit",
            ported(get(not_found::question_banks_action_not_found)),
        )
        .route(
            "/courses/{course_id}/question_banks/{question_bank_id}/questions",
            ported(get(question_banks::course_bank_questions)),
        )
        .route(
            "/accounts/{account_id}/question_banks/{question_bank_id}/questions",
            ported(get(question_banks::account_bank_questions)),
        )
        .route(
            "/courses/{course_id}/question_banks/{question_bank_id}/bookmark",
            ported(post(question_banks::course_bank_bookmark)),
        )
        .route(
            "/accounts/{account_id}/question_banks/{question_bank_id}/bookmark",
            ported(post(question_banks::account_bank_bookmark)),
        )
        .route(
            "/courses/{course_id}/question_banks/{question_bank_id}/move_questions",
            ported(post(question_banks::course_bank_move_questions)),
        )
        .route(
            "/accounts/{account_id}/question_banks/{question_bank_id}/move_questions",
            ported(post(question_banks::account_bank_move_questions)),
        )
        .route(
            "/courses/{course_id}/question_banks/{question_bank_id}/assessment_questions",
            ported(post(question_banks::course_aq_create)),
        )
        .route(
            "/accounts/{account_id}/question_banks/{question_bank_id}/assessment_questions",
            ported(post(question_banks::account_aq_create)),
        )
        .route(
            "/courses/{course_id}/question_banks/{question_bank_id}/assessment_questions/{id}",
            ported(
                put(question_banks::course_aq_put)
                    .patch(question_banks::course_aq_put)
                    .delete(question_banks::course_aq_delete)
                    .post(question_banks::course_aq_post_item),
            ),
        )
        .route(
            "/accounts/{account_id}/question_banks/{question_bank_id}/assessment_questions/{id}",
            ported(
                put(question_banks::account_aq_put)
                    .patch(question_banks::account_aq_put)
                    .delete(question_banks::account_aq_delete)
                    .post(question_banks::account_aq_post_item),
            ),
        )
        .merge(new_quizzes::routes())
}

/// `quizzes#index` through an AMS client route; `params[:path]` matters only
/// to `render_ams_service`, which the index hands to Rails.
async fn quizzes_index_glob(
    state: axum::extract::State<AppState>,
    axum::extract::Path((course, path)): axum::extract::Path<(String, String)>,
    req: axum::extract::Request,
) -> axum::response::Response {
    if path.contains('.') {
        // Rails reads a `.ext` off the glob as the format
        return crate::proxy::forward(state, req).await;
    }
    index_page::quizzes_index(state, axum::extract::Path(course), req).await
}

// `resources :quiz_groups` off the API reaches the API controller's actions.
type Ids3 = axum::extract::Path<(String, String, String)>;

async fn web_groups_index(
    state: axum::extract::State<AppState>,
    ids: axum::extract::Path<(String, String)>,
    req: axum::extract::Request,
) -> axum::response::Response {
    let app = state.0.clone();
    super::grading_content::web_alias(app, req, |a, r| groups_questions_api::groups_index(axum::extract::State(a), ids, r)).await
}

async fn web_groups_show(state: axum::extract::State<AppState>, ids: Ids3, req: axum::extract::Request) -> axum::response::Response {
    super::grading_content::web_alias(state.0, req, |a, r| groups_questions_api::groups_show(axum::extract::State(a), ids, r)).await
}

async fn web_groups_update(state: axum::extract::State<AppState>, ids: Ids3, req: axum::extract::Request) -> axum::response::Response {
    super::grading_content::web_alias(state.0, req, |a, r| groups_questions_api::groups_update(axum::extract::State(a), ids, r)).await
}

async fn web_groups_destroy(state: axum::extract::State<AppState>, ids: Ids3, req: axum::extract::Request) -> axum::response::Response {
    super::grading_content::web_alias(state.0, req, |a, r| groups_questions_api::groups_destroy(axum::extract::State(a), ids, r)).await
}

async fn web_groups_reorder(state: axum::extract::State<AppState>, ids: Ids3, req: axum::extract::Request) -> axum::response::Response {
    super::grading_content::web_alias(state.0, req, |a, r| groups_questions_api::groups_reorder(axum::extract::State(a), ids, r)).await
}

/// `PUT`/`PATCH /courses/:course_id/quizzes/:id`: `quizzes#update` off the API.
async fn web_quizzes_update(
    state: axum::extract::State<AppState>,
    ids: axum::extract::Path<(String, String)>,
    req: axum::extract::Request,
) -> axum::response::Response {
    super::grading_content::web_alias(state.0, req, |a, r| classic_writes::classic_quizzes_put_item(axum::extract::State(a), ids, r)).await
}

/// `PUT`/`PATCH /courses/:course_id/quizzes/:quiz_id/questions/:id`: `quiz_questions#update` off the API.
async fn web_questions_update(state: axum::extract::State<AppState>, ids: Ids3, req: axum::extract::Request) -> axum::response::Response {
    super::grading_content::web_alias(state.0, req, |a, r| questions_crud::questions_update(axum::extract::State(a), ids, r)).await
}

/// `PATCH /courses/:course_id/quizzes/:quiz_id/submissions/:id`: `quiz_submissions#update`, as PUT.
async fn web_quiz_submission_patch(state: axum::extract::State<AppState>, ids: Ids3, req: axum::extract::Request) -> axum::response::Response {
    super::grading_content::web_alias(state.0, req, |a, r| score_updates::update_web(axum::extract::State(a), ids, r)).await
}

/// `GET .../log/*full_path`: the glob is the client-side router's; Rails
/// routes it to `index` and ignores it.
async fn submission_events_log_glob(
    state: axum::extract::State<AppState>,
    axum::extract::Path((course, quiz, sub, _full_path)): axum::extract::Path<(String, String, String, String)>,
    req: axum::extract::Request,
) -> axum::response::Response {
    show_page::submission_events_log(state, axum::extract::Path((course, quiz, sub)), req).await
}
