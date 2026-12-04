//! `ExternalToolsController` actions in contexts the ported handlers don't
//! take (groups and accounts outside `/api/v1`, `jwt_token` for accounts,
//! `create_tool_with_verification`): `require_user` where the action has
//! it, the context, `require_access_to_context` and the action's own
//! authorization. The launches and writes themselves go to Rails.

use axum::extract::{Path, Request, State};
use axum::response::Response;

use super::{Env, Outcome, path_id};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};
use crate::page::error_pages::ErrorAt;

fn wants_json(req: &Request) -> bool {
    crate::routes::inbox::wants_json(req)
}

/// `render_unauthorized_action` (or `require_user`) off the API: the login
/// page or the 401 page in `at`, or a JSON 401/403.
fn refuse(call: &Call, json: bool, at: ErrorAt) -> Outcome {
    if json {
        if call.ctx.login.is_none() {
            return Ok(super::ims_services::with_no_store(call.error(ApiError::Unauthenticated)));
        }
        return crate::routes::files::web_refuse(call, true, "external_tools refusal");
    }
    // the 401 page is cached `no-cache`, as `discussion_entries#show`'s is
    Err(Fallback::unauthorized_at(ErrorAt { page_no_cache: true, ..at }))
}

/// `require_context` for a group: `api_find(Group.active, ...)`.
async fn group(e: &Env<'_>, raw: &str, json: bool) -> Result<Result<canvas_db::lti_rows::GroupRow, Outcome>, Fallback> {
    let gid = e.local_id(path_id(raw)?)?;
    match canvas_db::lti_rows::find_group(e.pool, gid).await?.filter(|g| g.workflow_state != "deleted") {
        Some(g) => Ok(Ok(g)),
        None if json => Ok(Err(Err(Fallback("external_tools group 404 as JSON")))),
        None => Ok(Err(Err(Fallback::not_found_at(ErrorAt::default())))),
    }
}

/// `GET /groups/:group_id/external_tools/:id` (also `.../new`),
/// `.../resource_selection` and `.../retrieve`: no `require_user`; the
/// group, then `require_access_to_context` (`:read`); the launch is Rails'.
pub async fn group_launch(State(app): State<AppState>, Path(p): Path<Vec<(String, String)>>, req: Request) -> Response {
    let raw = p.into_iter().find(|(k, _)| k == "group_id").map(|(_, v)| v).unwrap_or_default();
    let json = wants_json(&req);
    let post = req.method() == axum::http::Method::POST;
    let run = move |call: Call| async move {
        let e = Env::new(&call).await?;
        let g = match group(&e, &raw, json).await? {
            Ok(g) => g,
            Err(o) => return o,
        };
        if !e.grants_group(&g).await? {
            return refuse(&call, json, ErrorAt::new("Group", g.id, None));
        }
        Err(Fallback("external_tools launch in a group"))
    };
    if post {
        // `resource_selection` skips the authenticity token
        return api::serve_json_no_csrf(app, req, run).await;
    }
    api::serve(app, req, run).await
}

/// `PUT`/`PATCH`/`DELETE /groups/:group_id/external_tools/:id`:
/// `require_user`, the group, `:read`, then the tool in the group. The
/// actions only respond to JSON (anything else is Rails' 406).
pub async fn group_write(State(app): State<AppState>, Path((raw, raw_tool)): Path<(String, String)>, req: Request) -> Response {
    let json = wants_json(&req);
    if !json {
        let (parts, body) = req.into_parts();
        return crate::proxy::forward_parts(&app, parts, body, "external_tools non-JSON format (406)").await;
    }
    api::serve_json(app, req, move |call| async move {
        if let Some(res) = super::external_tools::require_user_halt(&call) {
            return Ok(res);
        }
        let e = Env::new(&call).await?;
        let g = match group(&e, &raw, json).await? {
            Ok(g) => g,
            Err(o) => return o,
        };
        if !e.grants_group(&g).await? {
            return refuse(&call, json, ErrorAt::new("Group", g.id, None));
        }
        let tid = e.local_id(path_id(&raw_tool)?)?;
        if canvas_db::lti_rows::find_active_tool_in_context(e.pool, "Group", g.id, tid).await?.is_none() {
            return Err(Fallback("external_tools group tool 404 as JSON"));
        }
        Err(Fallback("external_tools update or destroy in a group"))
    })
    .await
}

/// `POST /groups/:group_id/external_tools`: `require_user`, the group,
/// `authorized_action(@context, :manage_lti_add)`.
pub async fn group_create(State(app): State<AppState>, Path(raw): Path<String>, req: Request) -> Response {
    let json = wants_json(&req);
    api::serve_json(app, req, move |call| async move {
        if call.ctx.login.is_none() {
            // `require_user`: a JSON 401 without `no-store`
            if json {
                return Ok(call.error(ApiError::Unauthenticated));
            }
            return Err(Fallback::unauthorized_at(ErrorAt { no_context: true, ..ErrorAt::default() }));
        }
        let e = Env::new(&call).await?;
        let g = match group(&e, &raw, json).await? {
            Ok(g) => g,
            Err(o) => return o,
        };
        let _ = g;
        Err(Fallback("external_tools create in a group"))
    })
    .await
}

/// `GET /accounts/:account_id/external_tools/:id` (and resource_selection,
/// retrieve): the account, then `require_access_to_context`, which for an
/// account is `require_user`.
pub async fn account_launch(State(app): State<AppState>, Path(p): Path<Vec<(String, String)>>, req: Request) -> Response {
    let raw = p.into_iter().find(|(k, _)| k == "account_id").map(|(_, v)| v).unwrap_or_default();
    let json = wants_json(&req);
    let post = req.method() == axum::http::Method::POST;
    let run = move |call: Call| async move {
        let e = Env::new(&call).await?;
        let Some(acc) = e.find_account(path_id(&raw)?).await? else {
            if json {
                return Err(Fallback("external_tools account 404 as JSON"));
            }
            return Err(Fallback::not_found_at(ErrorAt::default()));
        };
        if call.ctx.login.is_none() {
            // an account's `require_access_to_context` is `require_user`
            if json {
                return Ok(call.error(ApiError::Unauthenticated));
            }
            return Err(Fallback::unauthorized_at(ErrorAt::new("Account", acc.id, None)));
        }
        Err(Fallback("external_tools launch in an account"))
    };
    if post {
        return api::serve_json_no_csrf(app, req, run).await;
    }
    api::serve(app, req, run).await
}

/// `GET /api/lti/accounts/:account_id/jwt_token`: the account, then
/// `require_user` (`require_access_to_context`); the launch is Rails'.
pub async fn account_jwt_token(State(app): State<AppState>, Path(raw): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| async move {
        let e = Env::new(&call).await?;
        if e.find_account(path_id(&raw)?).await?.is_none() {
            return e.render(ApiError::NotFound);
        }
        // `require_access_to_context`: a bare 401, without `no-store`
        if call.ctx.login.is_none() {
            return Ok(call.error(ApiError::Unauthenticated));
        }
        Err(Fallback("external_tools#jwt_token in an account"))
    })
    .await
}

/// `POST /api/v1/{courses,accounts}/:id/create_tool_with_verification`:
/// `require_user`, the context, `:read` (an account needs only the user),
/// then `authorized_action(@context, :update)` before the App Center call.
pub async fn create_tool_with_verification(State(app): State<AppState>, Path(p): Path<Vec<(String, String)>>, req: Request) -> Response {
    let course = p.iter().find(|(k, _)| k == "course_id").map(|(_, v)| v.clone());
    let account = p.iter().find(|(k, _)| k == "account_id").map(|(_, v)| v.clone());
    api::serve_json(app, req, move |call| async move {
        // `require_user` here answers without `no-store`
        if call.ctx.login.is_none() {
            return Ok(call.error(ApiError::Unauthenticated));
        }
        let e = Env::new(&call).await?;
        let ctx = if let Some(raw) = course {
            let cid = e.local_id(path_id(&raw)?)?;
            let Some(c) = canvas_db::lti_rows::find_course(e.pool, cid).await?.filter(|c| c.workflow_state != "deleted") else {
                return e.render(ApiError::NotFound);
            };
            let ctx = super::ContextKind::Course(c);
            if !e.grants_context(&ctx, "read").await? {
                return e.render(ApiError::Unauthorized);
            }
            ctx
        } else {
            let Some(a) = e.find_account(path_id(&account.unwrap_or_default())?).await? else {
                return e.render(ApiError::NotFound);
            };
            super::ContextKind::Account(a)
        };
        if !e.grants_context(&ctx, "update").await? {
            return e.render(ApiError::Unauthorized);
        }
        Err(Fallback("external_tools#create_tool_with_verification App Center call"))
    })
    .await
}
