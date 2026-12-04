//! The `before_action` chains of LTI 1.1/2.0 service and message routes
//! whose actions stay in Rails: the context, `require_user`, the bearer
//! token, and the read check. A request that passes them goes to Rails.

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};

use super::ims_services::{ServiceCall, serve_lti2_api, serve_lti_service};
use super::{ContextKind, Env, path_id};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};
use crate::page::error_pages::ErrorAt;

fn param(p: &[(String, String)], key: &str) -> Option<String> {
    p.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
}

/// `Lti::MessageController`: `require_context` (a course or an account),
/// then `require_user`; the launch or registration page is Rails'.
pub async fn message(State(app): State<AppState>, Path(p): Path<Vec<(String, String)>>, req: Request) -> Response {
    let course = param(&p, "course_id");
    let account = param(&p, "account_id");
    let post = req.method() == axum::http::Method::POST;
    let run = move |call: Call| async move {
        let e = Env::new(&call).await?;
        let at = if let Some(raw) = course {
            let cid = e.local_id(path_id(&raw)?)?;
            match canvas_db::lti_rows::find_course(e.pool, cid).await?.filter(|c| c.workflow_state != "deleted") {
                Some(c) => ErrorAt::new("Course", c.id, None),
                None => return Err(Fallback::not_found_at(ErrorAt::default())),
            }
        } else {
            match e.find_account(path_id(&account.unwrap_or_default())?).await? {
                Some(a) => ErrorAt::new("Account", a.id, None),
                None => return Err(Fallback::not_found_at(ErrorAt::default())),
            }
        };
        if call.ctx.login.is_none() {
            return Err(Fallback::unauthorized_at(at));
        }
        Err(Fallback("lti message launch or registration"))
    };
    if post {
        // `registration` skips `verify_authenticity_token`
        return api::serve_json_no_csrf(app, req, run).await;
    }
    api::serve(app, req, run).await
}

/// `Lti::MembershipServiceController`: the course or group, then a
/// signed-in user needs `:read`; without one the root account must allow
/// tool access (else `head :unauthorized`) and the OAuth check is Rails'.
pub async fn membership_service(State(app): State<AppState>, Path(p): Path<Vec<(String, String)>>, req: Request) -> Response {
    let course = param(&p, "course_id");
    let group = param(&p, "group_id");
    api::serve(app, req, move |call| async move {
        let e = Env::new(&call).await?;
        let (ctx, root) = if let Some(raw) = course {
            let cid = e.local_id(path_id(&raw)?)?;
            let Some(c) = canvas_db::lti_rows::find_course(e.pool, cid).await?.filter(|c| c.workflow_state != "deleted") else {
                return e.render(ApiError::NotFound);
            };
            let root = c.root_account_id;
            (Ok(ContextKind::Course(c)), root)
        } else {
            let gid = e.local_id(path_id(&group.unwrap_or_default())?)?;
            let Some(g) = canvas_db::lti_rows::find_group(e.pool, gid).await?.filter(|g| g.workflow_state != "deleted") else {
                return e.render(ApiError::NotFound);
            };
            let root = g.root_account_id;
            (Err(g), root)
        };
        if e.user_id().is_some() {
            let ok = match &ctx {
                Ok(c) => e.grants_context(c, "read").await?,
                Err(g) => e.grants_group(g).await?,
            };
            if !ok {
                return e.render(ApiError::Unauthorized);
            }
            return Err(Fallback("lti membership service page"));
        }
        if !e.account_flag(root, "membership_service_for_lti_tools").await? {
            return Ok(head_unauthorized());
        }
        Err(Fallback("lti membership service OAuth signature"))
    })
    .await
}

fn head_unauthorized() -> Response {
    let mut res = StatusCode::UNAUTHORIZED.into_response();
    res.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html"));
    res
}

/// `authorized_lti2_tool`: without a valid LTI 2 access token,
/// `render_unauthorized_action` (no user is loaded).
fn lti2_token(call: &ServiceCall) -> Option<Response> {
    let Some(jwt) = call.bearer_token() else {
        return Some(call.error(ApiError::Unauthenticated));
    };
    match super::crypto::validate_lti2_access_token(jwt, &call.host, call.now()) {
        Ok(_) => None,
        Err(_) => Some(call.error(ApiError::Unauthenticated)),
    }
}

/// `Lti::SubscriptionsApiController` and `Lti::SubmissionsApiController`:
/// the token; the tool's service checks and the action are Rails'.
pub async fn lti2_service(State(app): State<AppState>, req: Request) -> Response {
    serve_lti2_api(app, req, move |call| async move {
        if let Some(res) = lti2_token(&call) {
            return Ok(res);
        }
        Err(Fallback("lti2 subscriptions or submissions service"))
    })
    .await
}

/// `Lti::SubmissionsApiController#attachment`: `around_action
/// :activate_tool_shard` answers a missing or invalid token first.
pub async fn lti2_attachment(State(app): State<AppState>, req: Request) -> Response {
    serve_lti_service(app, req, move |call| async move {
        // `render_unauthorized` for a missing or unreadable token
        if lti2_token(&call).is_some() {
            return Ok(call.json(StatusCode::UNAUTHORIZED, serde_json::json!({"error": "unauthorized"})));
        }
        Err(Fallback("lti2 submission attachment"))
    })
    .await
}

/// `Lti::IMS::AuthorizationController` and `Lti::IMS::ToolProxyController`
/// in a course: `require_context` only (no user is loaded); the JWT or
/// OAuth checks are Rails'.
pub async fn course_service(State(app): State<AppState>, Path(raw): Path<String>, req: Request) -> Response {
    serve_lti_service(app, req, move |call| async move {
        let shard = call.default_shard().await?;
        let cid = call.local_id(&raw, shard)?;
        if canvas_db::lti_rows::find_course(&call.pool, cid).await?.filter(|c| c.workflow_state != "deleted").is_none() {
            return Ok(call.error(ApiError::NotFound));
        }
        Err(Fallback("lti2 authorization or tool proxy in a course"))
    })
    .await
}

/// `Lti::TokenController`: `require_user`, then `require_site_admin`
/// (`:update` on site admin); the token is Rails'.
pub async fn token(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, move |call| async move {
        if let Some(res) = super::gates::require_login(&call) {
            return Ok(res);
        }
        if let Some(res) = crate::routes::sis_jobs::require_site_admin_permission(&call, "update").await? {
            return Ok(res);
        }
        Err(Fallback("lti developer token"))
    })
    .await
}
