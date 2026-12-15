//! `SmartSearchController#search` (`GET /api/v1/courses/:course_id/smartsearch`).

use serde_json::json;
use axum::Router;
use axum::extract::{Path, Request, State};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use canvas_db::polls_ai as db;

use super::{Env, Outcome, parse_id};
use crate::AppState;
use crate::api::{self, ApiError, Fallback};
use crate::routes::ported;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/courses/{course_id}/smartsearch", ported(get(search)))
        .route("/api/v1/courses/{course_id}/smartsearch/log", ported(get(log)))
        .route("/api/v1/courses/{course_id}/smartsearch/index_status", ported(get(index_status)))
}

/// `require_context` for these two actions, which skip `require_user`:
/// `api_find(Course.active, params[:course_id])`.
async fn active_course(call: &crate::api::Call, raw: &str) -> Result<Option<db::CourseRow>, Fallback> {
    let id = parse_id(raw)?;
    let pool = call.ctx.app.db.default_pool();
    Ok(db::find_course(pool, id).await?.filter(|c| c.workflow_state != "deleted"))
}

/// `SmartSearchController#log`: the params only go to the request log.
async fn log(State(app): State<AppState>, Path(course_id): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| async move {
        // a logged-out request is refused before the context lookup
        if call.ctx.login.is_none() {
            return Ok(call.error(ApiError::Unauthenticated));
        }
        if active_course(&call, &course_id).await?.is_none() {
            return Ok(call.error(ApiError::NotFound));
        }
        Ok(axum::http::StatusCode::NO_CONTENT.into_response())
    })
    .await
}

/// `SmartSearchController#index_status`: unauthorized unless
/// `smart_search_available?`, which needs the `:smart_search` flag and a
/// Bedrock client. With the flag on, Rails' Bedrock lookup decides.
async fn index_status(State(app): State<AppState>, Path(course_id): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| async move {
        if call.ctx.login.is_none() {
            return Ok(call.error(ApiError::Unauthenticated));
        }
        let Some(course) = active_course(&call, &course_id).await? else {
            return Ok(call.error(ApiError::NotFound));
        };
        let e = match Env::new(&call).await? {
            Ok(e) => e,
            Err(err) => return Ok(call.error(err)),
        };
        if !available(&e, course.id).await? {
            return Ok(call.error(ApiError::Unauthorized));
        }
        let version = embedding_version(&e, course.id).await?;
        let progress = check_course(&e, course.id, version).await?;
        Ok(call.json(json!({
            "status": if version.is_some() { "indexed" } else { "indexing" },
            "progress":progress
        })))
    })
    .await
}

async fn search(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| async move {
        let e = match Env::new(&call).await? {
            Ok(e) => e,
            Err(err) => return Ok(call.error(err)),
        };
        handle_search(&e, &course_id).await
    })
    .await
}

async fn handle_search(e: &Env<'_>, course_id_raw: &str) -> Outcome {
    let course_id = parse_id(course_id_raw)?;
    let Some(course) = db::find_course(e.pool, course_id).await? else {
        return Ok(e.call.error(ApiError::NotFound));
    };
    if course.workflow_state == "deleted" && !crate::api::find::includes_deleted_courses(&e.call.ctx) {
        return Ok(e.call.error(ApiError::NotFound));
    }
    if !e.course_grants(course.id, &["read"]).await?[0] {
        return Ok(e.call.error(ApiError::Unauthorized));
    }
    if !available(e, course.id).await? {
        return Ok(e.call.error(ApiError::Unauthorized));
    }
    let Some(query) = e.call.params.value("q") else {
        return Ok(e.call.enc.render(axum::http::StatusCode::BAD_REQUEST, json!({"error":"missing 'q' param"})));
    };
    let version = embedding_version(e, course.id).await?;
    let text = query.ruby_to_s();
    let (results, link) = if text.trim().is_empty() {
        (Vec::new(), String::new())
    } else {
        if e.call.params.get("page").is_some_and(api::paginate::bookmark_page_invalid) {
            return Ok(e.call.error(api::paginate::invalid_page()));
        }
        super::search_results::query(e, course.id, version.unwrap_or(2), &text).await?
    };
    let progress = check_course(e, course.id, version).await?;
    let mut response = json!({"results":results});
    if version.is_none() {
        response["status"] = json!("index_incomplete");
        response["indexing_progress"] = json!(progress);
    }
    let response = e.call.json(response);
    Ok(if link.is_empty() {response} else {api::with_link(response, &link)})
}

async fn available(e: &Env<'_>, course: i64) -> Result<bool, Fallback> {
    Ok(e.course_feature_enabled(course, "smart_search").await?
        && !crate::routes::discussions::llm_summary::bedrock_creds_missing(e.call.ctx.app.test_mode).await?)
}

async fn embedding_version(e: &Env<'_>, course: i64) -> Result<Option<i64>, Fallback> {
    let Some(settings) = canvas_db::module_events::course_settings_yaml(e.pool, course).await? else {
        return Ok(None);
    };
    let settings = api::raised::yaml(&settings)?;
    Ok(settings.get("search_embedding_version").and_then(|v| v.as_i64()))
}

async fn check_course(e: &Env<'_>, course: i64, version: Option<i64>) -> Result<i64, Fallback> {
    use canvas_jobs::ruby::{PerformableMethod, RubyJob, RubyOptions, RubyValue, Sender};
    if version == Some(2) {
        return Ok(100);
    }
    let gid = crate::routes::speedgrader::common::global_id(e.pool, course).await?;
    let (total, indexed) = db::embedding_counts(e.pool, course).await?;
    let method = PerformableMethod::on_module("SmartSearch", "index_course")
        .arg(RubyValue::ActiveRecord {class:"Course".into(), id: course})
        .sender(Sender::SelfObject);
    let options = RubyOptions {
        singleton: Some(format!("smart_search_index_course_{gid}")),
        ..RubyOptions::default()
    };
    let mut conn = e.pool.acquire().await?;
    canvas_jobs::ruby::enqueue(&mut conn, &RubyJob::PerformableMethod(method), &options, e.call.ctx.clock.now_naive())
        .await.map_err(Fallback::after_write)?;
    if total == 0 {
        return Err(Fallback::after_write(crate::after_write::RubyError {
            class: "FloatDomainError", message: "NaN".into(),
        }));
    }
    Ok(indexed*100/total)
}
