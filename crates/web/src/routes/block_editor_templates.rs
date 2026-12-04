//! `BlockEditorTemplatesApiController` (`/api/v1/courses/:course_id/block_editor_templates`).
//!
//! Every action is gated by the `block_editor` and `block_template_editor`
//! account flags (both `state: disabled`). With them off, `template_editor?`
//! is false for everyone, so the writes answer their 403 before touching a
//! row and `index` reaches its bare `render status: :forbidden`. An enabled
//! flag still goes to Rails.

use axum::extract::{Path, Request, State};
use axum::response::Response;
use axum::routing::{get, post, put};
use axum::Router;
use canvas_flags::{Env, Target};
use serde_json::json;

use super::ported;
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};
use crate::routes::courses::{Outcome, accept_language, english, english_context, find_course, require_user};

pub fn routes() -> Router<AppState> {
    let base = "/api/v1/courses/{course_id}/block_editor_templates";
    Router::new()
        .route("/api/v1/courses/{course_id}/block_editor_templates", ported(get(index).post(create)))
        .route(&format!("{base}/can_edit"), ported(get(can_edit)))
        .route(&format!("{base}/{{id}}"), ported(put(update).delete(destroy)))
        .route(&format!("{base}/{{id}}/publish"), ported(post(publish)))
}

#[derive(Clone, Copy)]
enum Act {
    Index,
    Create,
    Update,
    Publish,
    Destroy,
    CanEdit,
}

async fn index(State(app): State<AppState>, Path(c): Path<String>, req: Request) -> Response {
    serve(app, c, Act::Index, req).await
}
async fn create(State(app): State<AppState>, Path(c): Path<String>, req: Request) -> Response {
    serve(app, c, Act::Create, req).await
}
async fn can_edit(State(app): State<AppState>, Path(c): Path<String>, req: Request) -> Response {
    serve(app, c, Act::CanEdit, req).await
}
async fn update(State(app): State<AppState>, Path((c, _)): Path<(String, String)>, req: Request) -> Response {
    serve(app, c, Act::Update, req).await
}
async fn destroy(State(app): State<AppState>, Path((c, _)): Path<(String, String)>, req: Request) -> Response {
    serve(app, c, Act::Destroy, req).await
}
async fn publish(State(app): State<AppState>, Path((c, _)): Path<(String, String)>, req: Request) -> Response {
    serve(app, c, Act::Publish, req).await
}

async fn serve(app: AppState, course: String, act: Act, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| action(call, course, act, lang)).await
}

async fn action(
    call: Call,
    raw: String,
    act: Act,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    // the API's `require_user` halts before `require_context`
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;
    let me = call.ctx.login.as_ref().map(|l| l.user.id).ok_or(Fallback("block editor without a user"))?;
    if let Act::Index = act {
        // `@context.account.feature_enabled?(:block_editor)`
        if flag(&call, course.account_id, "block_editor").await? {
            return Err(Fallback("block_editor index with the flag on"));
        }
        // `render status: :forbidden` with no body renders the action's
        // template, and there is none: `rescue_from ActionView::MissingTemplate`
        // rescues at level :info, which writes no ErrorReport (so no id)
        let body = json!({ "errors": [{ "message": "An error occurred.", "error_code": "internal_server_error" }] });
        return Ok(call.error(ApiError::Json(axum::http::StatusCode::INTERNAL_SERVER_ERROR, body)));
    }
    // `template_editor?` / `global_template_editor?` start with
    // `@current_user.account.feature_enabled?` of both flags
    let pool = call.ctx.app.db.default_pool();
    let account = match canvas_db::unreg_a_rows::user_pseudonym_account(pool, me).await.map_err(api::raised::db_err)? {
        Some(a) => a,
        None => canvas_db::accounts::special(pool, "default").await.map_err(api::raised::db_err)?.ok_or(Fallback("no default account"))?.id,
    };
    if flag(&call, account, "block_editor").await? && flag(&call, account, "block_template_editor").await? {
        return Err(Fallback("block template editor flags on"));
    }
    let message = match act {
        Act::CanEdit => return Ok(call.json(json!({ "can_edit": false, "can_edit_global": false }))),
        Act::Create => "Cannot create block templates.",
        Act::Update => "Cannot update block templates.",
        Act::Publish => "Cannot publish block templates.",
        Act::Destroy => "Cannot delete block templates.",
        Act::Index => unreachable!(),
    };
    Ok(call.error(ApiError::Json(axum::http::StatusCode::FORBIDDEN, json!({ "message": message }))))
}

async fn flag(call: &Call, account_id: i64, name: &str) -> Result<bool, Fallback> {
    let app = &call.ctx.app;
    let pool = app.db.default_pool();
    let site_admin = canvas_db::accounts::special(pool, "site_admin").await.map_err(api::raised::db_err)?.ok_or(Fallback("no site admin"))?.id;
    let env = Env {
        pool,
        registry: &app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: app.test_mode,
    };
    let target = Target::account(&env, account_id).await.map_err(api::raised::db_err)?;
    env.feature_enabled(&target, name).await.map_err(api::raised::db_err)
}
