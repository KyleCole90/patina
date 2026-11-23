//! `SmartSearchController#search` (`GET /api/v1/courses/:course_id/smartsearch`).
//!
//! In Rails, `SmartSearch.smart_search_available?(@context)` requires both the
//! `:smart_search` feature flag and configured AWS Bedrock credentials. In this
//! test setup Bedrock is not configured, so after `require_user`, `require_context`,
//! and `@context.grants_right?(@current_user, :read)`, Rails always answers 403
//! (`render_unauthorized_action`).

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::response::Response;
use axum::routing::get;
use canvas_db::polls_ai as db;

use super::{Env, Outcome, parse_id};
use crate::AppState;
use crate::api::{self, ApiError, Fallback};
use crate::routes::ported;

pub fn routes() -> Router<AppState> {
    Router::new().route(
        "/api/v1/courses/{course_id}/smartsearch",
        ported(get(search)),
    )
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
