//! `ExternalToolsController` actions in contexts the ported handlers don't
//! take (groups and accounts outside `/api/v1`, `jwt_token` for accounts,
//! `create_tool_with_verification`): `require_user` where the action has
//! it, the context, `require_access_to_context` and the action's own
//! authorization. A group never owns a tool.

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;

use super::{Env, Outcome, path_id, launches::other_context::{self, Context}};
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
        return crate::routes::files::web_refuse(call, true, Default::default());
    }
    // the 401 page is cached `no-cache`, as `discussion_entries#show`'s is
    Err(Fallback::unauthorized_at(ErrorAt { page_no_cache: true, ..at }))
}

/// `require_context` for a group: `api_find(Group.active, ...)`.
async fn group(e: &Env<'_>, raw: &str) -> Result<Result<canvas_db::lti_rows::GroupRow, Outcome>, Fallback> {
    let Some(gid) = api::find::group_id(&e.call.ctx, path_id(raw)?).await? else {
        return Ok(Err(Err(Fallback::not_found_at(ErrorAt::default()))));
    };
    match canvas_db::lti_rows::find_group(e.pool, gid).await?.filter(|g| g.workflow_state != "deleted") {
        Some(g) => Ok(Ok(g)),
        None => Ok(Err(Err(Fallback::not_found_at(ErrorAt::default())))),
    }
}

/// `GET /groups/:group_id/external_tools/:id` (also `.../new`),
/// `.../resource_selection` and `.../retrieve`: no `require_user`; the
/// group, then `require_access_to_context` (`:read`).
pub async fn group_launch(State(app): State<AppState>, Path(p): Path<Vec<(String, String)>>, req: Request) -> Response {
    let tool_id = p.iter().find(|(k, _)| k == "id").map(|(_, v)| v.clone());
    let raw = p.into_iter().find(|(k, _)| k == "group_id").map(|(_, v)| v).unwrap_or_default();
    let json = wants_json(&req);
    let post = req.method() == axum::http::Method::POST;
    let parts = super::authorize::capture_parts(&req);
    let selection = req.uri().path().ends_with("/resource_selection");
    let run = move |call: Call| async move {
        let e = Env::new(&call).await?;
        let g = match group(&e, &raw).await? {
            Ok(g) => g,
            Err(o) => return o,
        };
        if !e.grants_group(&g).await? {
            return refuse(&call, json, ErrorAt::new("Group", g.id, None));
        }
        let mut req = crate::page::Req::from_parts(call.ctx, &parts);
        req.params = call.params;
        Box::pin(other_context::launch(req, &parts, Context::Group(g), tool_id, selection)).await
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
pub async fn group_write(State(app): State<AppState>, Path((raw, _raw_tool)): Path<(String, String)>, req: Request) -> Response {
    let json = wants_json(&req);
    api::serve_json(app, req, move |call| async move {
        if let Some(res) = super::external_tools::require_user_halt(&call) {
            return Ok(res);
        }
        let e = Env::new(&call).await?;
        let g = match group(&e, &raw).await? {
            Ok(g) => g,
            Err(o) => return o,
        };
        if !e.grants_group(&g).await? {
            return refuse(&call, json, ErrorAt::new("Group", g.id, None));
        }
        // ContextToolFinder.only_for(group) calls Group#context_external_tools,
        // which is ContextExternalTool.none regardless of the requested id.
        Err(Fallback::not_found_at(ErrorAt::new("Group", g.id, None)))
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
            if json && let Some(response) = super::external_tools::require_user_halt(&call) {
                return Ok(response);
            }
            return Err(Fallback::unauthorized_at(ErrorAt { no_context: true, ..ErrorAt::default() }));
        }
        let e = Env::new(&call).await?;
        let g = match group(&e, &raw).await? {
            Ok(g) => g,
            Err(o) => return o,
        };
        // Group has no manage_lti_add right, even for a group manager.
        refuse(&call, json, ErrorAt::new("Group", g.id, None))
    })
    .await
}

/// `GET /accounts/:account_id/external_tools/:id` (and resource_selection,
/// retrieve): the account, then `require_access_to_context`, which for an
/// account is `require_user`.
pub async fn account_launch(State(app): State<AppState>, Path(p): Path<Vec<(String, String)>>, req: Request) -> Response {
    let tool_id = p.iter().find(|(k, _)| k == "id").map(|(_, v)| v.clone());
    let raw = p.into_iter().find(|(k, _)| k == "account_id").map(|(_, v)| v).unwrap_or_default();
    let json = wants_json(&req);
    let post = req.method() == axum::http::Method::POST;
    // `show`: an HTML launch
    if let Some(tool_id) = tool_id.clone().filter(|_| !post && !req.uri().path().ends_with("/resource_selection")) {
        let parts = super::authorize::capture_parts(&req);
        return crate::page::serve(app, req, move |req| async move {
            let pool = req.ctx.app.db.default_pool();
            let shard = canvas_db::default_shard_id(pool).await?;
            let id = canvas_core::id::GlobalId::parse(&raw).ok_or(Fallback::NOT_FOUND)?;
            if id.shard() != 0 && id.shard() != shard {
                return Err(Fallback::not_found_at(ErrorAt::default()));
            }
            if canvas_db::lti_rows::find_account(pool, id.local()).await?.is_none() {
                return Err(Fallback::not_found_at(ErrorAt::default()));
            }
            if req.ctx.login.is_none() {
                return Err(Fallback::unauthorized_at(ErrorAt::new("Account", id.local(), None)));
            }
            super::launches::account_show_html_with_headers(req, id.local(), tool_id, &parts).await
        })
        .await;
    }
    let parts = super::authorize::capture_parts(&req);
    let selection = req.uri().path().ends_with("/resource_selection");
    let run = move |call: Call| async move {
        let e = Env::new(&call).await?;
        let Some(acc) = e.find_account(path_id(&raw)?).await? else {
            return Err(Fallback::not_found_at(ErrorAt::default()));
        };
        if call.ctx.login.is_none() {
            // an account's `require_access_to_context` is `require_user`
            if json {
                return Ok(call.error(ApiError::Unauthenticated));
            }
            return Err(Fallback::unauthorized_at(ErrorAt::new("Account", acc.id, None)));
        }
        let mut req = crate::page::Req::from_parts(call.ctx, &parts);
        req.params = call.params;
        Box::pin(other_context::launch(req, &parts, Context::Account(acc), tool_id, selection)).await
    };
    if post {
        return api::serve_json_no_csrf(app, req, run).await;
    }
    api::serve(app, req, run).await
}

/// `GET /api/lti/accounts/:account_id/jwt_token`.
pub async fn account_jwt_token(State(app): State<AppState>, Path(raw): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| async move {
        let e = Env::new(&call).await?;
        let Some(acc) = e.find_account(path_id(&raw)?).await? else {
            return e.render(ApiError::NotFound);
        };
        // `require_access_to_context`: a bare 401, without `no-store`
        if call.ctx.login.is_none() {
            return Ok(call.error(ApiError::Unauthenticated));
        }
        super::launches::jwt_token::jwt_token(&e, super::ContextKind::Account(acc)).await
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
            let cid = e.course_id(path_id(&raw)?).await?;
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
        if let Some(url) = app_config_url(&e, ctx.account_id()).await? {
            return super::external_tools::create_from_center(&e, ctx, url).await;
        }
        let field = |key: &str| {
            e.call.params.value(key)
                .filter(|p| key != "shared_secret" || (!p.blank() && **p != api::Param::Bool(false)))
                .and_then(|p| super::reg_services::ar_string(&p.to_json()))
                .unwrap_or_default()
        };
        let (name, key, secret) = (field("name"), field("consumer_key"), field("shared_secret"));
        e.render(ApiError::Json(StatusCode::BAD_REQUEST, unsaved_by_url_errors(&name, &key, &secret)))
    })
    .await
}

/// `render json: @tool.errors` for a `by_url` tool with no `config_url`
/// and no settings: the presence checks in validation order, then
/// `validates :config_url, presence` and `url_or_domain_is_set`.
fn unsaved_by_url_errors(name: &str, key: &str, secret: &str) -> serde_json::Value {
    serde_json::Value::Object(super::external_tools::validate_configured_tool(
        name, key, secret, None, None, &serde_json::Map::new(), Some(("config_url", "can't be blank")),
    ))
}

/// AppCenter::AppApi#get_app_config_url. A failed HTTP request, missing
/// config_xml_url or disabled plugin leaves config_url blank.
async fn app_config_url(e: &Env<'_>, account_id: i64) -> Result<Option<String>, Fallback> {
    use api::{Param, raised};
    let Some((Some(raw), disabled)) = canvas_db::settings::plugin_setting(e.pool, "app_center").await? else {
        return Ok(None);
    };
    if disabled == Some(true) { return Ok(None); }
    let settings = raised::yaml(&raw)?;
    let base = settings.get("base_url").and_then(|v| v.as_str()).unwrap_or("https://www.eduappcenter.com");
    if base.is_empty() { return Ok(None); }
    let mut token = settings.get("token").and_then(|v| v.as_str()).unwrap_or_default().to_owned();
    for account in canvas_db::lti_rows::account_chain(e.pool, account_id).await? {
        let Some(raw) = account.settings else { continue };
        let account_settings = raised::yaml(&raw)?;
        if let Some(value) = account_settings.get("app_center_access_token")
            && let Some(text) = value.get("value").unwrap_or(value).as_str().filter(|s| !s.trim().is_empty())
        {
            token = text.to_owned();
            break;
        }
    }
    let params = &e.call.params;
    let id = params.value("app_center_id").map(Param::ruby_to_s).unwrap_or_default();
    let endpoint = format!("{base}/api/v1/lti_apps/{id}?access_token={token}&offset=0");
    let Ok(response) = crate::canvas_http::get(&endpoint, 10, e.call.ctx.app.test_mode).await else { return Ok(None) };
    let Ok(data) = serde_json::from_slice::<serde_json::Value>(&response.body) else { return Ok(None) };
    let Some(url) = data["config_xml_url"].as_str() else { return Ok(None) };
    let query = match params.value("config_settings") {
        None | Some(Param::Null | Param::Bool(false)) => String::new(),
        Some(Param::Hash(h)) => h.iter().map(|(k, v)| format!("{k}={}", v.ruby_to_s())).collect::<Vec<_>>().join("&"),
        Some(Param::List(items)) => items.iter().map(|item| match item {
            Param::List(pair) => format!("{}={}", pair.first().map(Param::ruby_to_s).unwrap_or_default(),
                pair.get(1).map(Param::ruby_to_s).unwrap_or_default()),
            v => format!("{}=", v.ruby_to_s()),
        }).collect::<Vec<_>>().join("&"),
        Some(other) => return Err(Fallback::no_method_on("map", other)),
    };
    if query.is_empty() {
        Ok(Some(url.to_owned()))
    } else {
        let sep = if url.split_once('?').is_some_and(|(_, q)| !q.is_empty()) { '&' } else { '?' };
        Ok(Some(format!("{url}{sep}{query}")))
    }
}
