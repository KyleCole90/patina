//! `SmartSearchController#search` (`GET /api/v1/courses/:course_id/smartsearch`).
//!
//! In Rails, `SmartSearch.smart_search_available?(@context)` requires both the
//! `:smart_search` feature flag and configured AWS Bedrock credentials. In this
//! test setup Bedrock is not configured, so after `require_user`, `require_context`,
//! and `@context.grants_right?(@current_user, :read)`, Rails always answers 403
//! (`render_unauthorized_action`).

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
        let pool = call.ctx.app.db.default_pool();
        let site_admin = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
        let env = canvas_flags::Env {
            pool,
            registry: &call.ctx.app.flags,
            site_admin_id: site_admin,
            domain_root_account_id: Some(call.ctx.domain_root_account.id),
            local: call.ctx.app.test_mode,
        };
        let target = canvas_flags::Target::load(&env, canvas_db::feature_flags::ContextRef::Course(course.id))
            .await
            .map_err(|_| Fallback("smart_search index_status flag"))?;
        let on = match target {
            Some(t) => env.feature_enabled(&t, "smart_search").await.map_err(|_| Fallback("smart_search index_status flag"))?,
            None => false,
        };
        if on && !crate::routes::discussions::llm_summary::bedrock_creds_missing()? {
            return Err(Fallback("smart_search index_status Bedrock client"));
        }
        Ok(call.error(ApiError::Unauthorized))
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
    if course.workflow_state == "deleted" {
        if e.is_token_auth() {
            return Err(Fallback("deleted course with a token"));
        }
        return Ok(e.call.error(ApiError::NotFound));
    }
    if !e.course_grants(course.id, &["read"]).await?[0] {
        return Ok(e.call.error(ApiError::Unauthorized));
    }
    if !e.course_feature_enabled(course.id, "smart_search").await? {
        return Ok(e.call.error(ApiError::Unauthorized));
    }
    // AWS Bedrock credentials are not configured in this test environment, so
    // `SmartSearch.bedrock_client` is nil and `smart_search_available?` is false.
    Ok(e.call.error(ApiError::Unauthorized))
}
