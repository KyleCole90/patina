//! Custom Data, CommMessages, PageViews, and Messages HTML endpoints:
//! - `GET/PUT/DELETE /api/v1/users/{user_id}/custom_data(/*scope)`
//! - `GET /api/v1/comm_messages`
//! - `GET /api/v1/users/{user_id}/page_views`
//! - `GET /users/{user_id}/messages/{message_id}/html_message`

use std::collections::HashMap;

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use canvas_db::users_rows as db;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, UserId};
use serde_json::{Map, Value, json};

use super::{Outcome, Perm, fmt_time, opt_time, require_user, unauthorized};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page, Param};

const PAGE_VIEWS_MAX_PER_PAGE: i64 = 200;

// ============================================================================
// Custom Data (`CustomDataController`)
// ============================================================================

pub async fn get_root(State(app): State<AppState>, Path(user_id): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| get_data_action(call, user_id, None)).await
}

pub async fn get_scoped(
    State(app): State<AppState>,
    Path((user_id, scope)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| get_data_action(call, user_id, Some(scope))).await
}

pub async fn set_root(State(app): State<AppState>, Path(user_id): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| set_data_action(call, user_id, None)).await
}

pub async fn set_scoped(
    State(app): State<AppState>,
    Path((user_id, scope)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| set_data_action(call, user_id, Some(scope))).await
}

pub async fn delete_root(State(app): State<AppState>, Path(user_id): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| delete_data_action(call, user_id, None)).await
}

pub async fn delete_scoped(
    State(app): State<AppState>,
    Path((user_id, scope)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| delete_data_action(call, user_id, Some(scope))).await
}

fn require_namespace(call: &Call) -> Result<String, Response> {
    let ns = call.params.get("ns").unwrap_or("").trim();
    if ns.is_empty() {
        Err(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "message": "invalid namespace" }),
        )))
    } else {
        Ok(call.params.get("ns").unwrap().to_string())
    }
}

fn scope_keys(scope: Option<&str>) -> Vec<String> {
    let full = match scope {
        Some(s) if !s.is_empty() => format!("d/{s}"),
        _ => "d/".to_string(),
    };
    // Ruby `"d/".split("/")` => `["d"]`, `"d/a/b".split("/")` => `["d", "a", "b"]`
    let mut parts: Vec<String> = full.split('/').map(str::to_string).collect();
    while parts.last().is_some_and(|s| s.is_empty()) {
        parts.pop();
    }
    parts
}

fn param_to_json(p: &Param) -> Result<Value, Fallback> {
    Ok(match p {
        Param::Null => Value::Null,
        Param::Bool(b) => Value::Bool(*b),
        Param::Str(s) => Value::String(s.clone()),
        Param::Num(s) => serde_json::from_str(s).unwrap_or(Value::Null),
        Param::List(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(param_to_json(item)?);
            }
            Value::Array(out)
        }
        Param::Hash(h) => {
            let mut map = Map::new();
            for (k, v) in h {
                map.insert(k.clone(), param_to_json(v)?);
            }
            Value::Object(map)
        }
    })
}

fn ruby_type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "NilClass",
        Value::Bool(true) => "TrueClass",
        Value::Bool(false) => "FalseClass",
        Value::Number(n) if n.is_i64() || n.is_u64() => "Integer",
        Value::Number(_) => "Float",
        Value::String(_) => "String",
        Value::Array(_) => "Array",
        Value::Object(_) => "Hash",
    }
}

fn hash_get_data<'a>(root: &'a Value, keys: &[String]) -> Result<&'a Value, &'static str> {
    let mut cur = root;
    for k in keys {
        let Some(obj) = cur.as_object() else {
            return Err("invalid scope for hash");
        };
        cur = match obj.get(k) {
            Some(v) => v,
            None => return Ok(&Value::Null),
        };
    }
    Ok(cur)
}

struct WriteConflict {
    conflict_scope: String,
    type_at_conflict: &'static str,
    value_at_conflict: Value,
}

fn hash_set_data(root: &mut Value, keys: &[String], data: Value) -> Result<bool, WriteConflict> {
    if !root.is_object() {
        *root = Value::Object(Map::new());
    }
    let (last, parents) = keys.split_last().expect("scope always has 'd'");
    let mut cur = root;
    for (idx, k) in parents.iter().enumerate() {
        let obj = cur.as_object_mut().unwrap();
        if !obj.contains_key(k) || obj.get(k).is_some_and(Value::is_null) {
            obj.insert(k.clone(), Value::Object(Map::new()));
        } else if !obj.get(k).is_some_and(Value::is_object) {
            let existing = obj.get(k).unwrap().clone();
            return Err(WriteConflict {
                conflict_scope: parents[1..=idx].join("/"),
                type_at_conflict: ruby_type_name(&existing),
                value_at_conflict: existing,
            });
        }
        cur = obj.get_mut(k).unwrap();
    }
    let obj = cur.as_object_mut().unwrap();
    let overwrite = obj.get(last).is_some_and(|v| !v.is_null());
    obj.insert(last.clone(), data);
    Ok(overwrite)
}

fn hash_delete_data(root: &mut Value, keys: &[String]) -> Result<Value, &'static str> {
    fn rec(cur: &mut Value, keys: &[String]) -> Result<Value, &'static str> {
        let Some(obj) = cur.as_object_mut() else {
            return Err("invalid scope for hash");
        };
        let k = &keys[0];
        if keys.len() == 1 {
            obj.remove(k).ok_or("invalid scope for hash")
        } else {
            let child = obj.get_mut(k).ok_or("invalid scope for hash")?;
            if child.is_null() {
                return Err("invalid scope for hash");
            }
            let removed = rec(child, &keys[1..])?;
            if child.as_object().is_some_and(Map::is_empty) {
                obj.remove(k);
            }
            Ok(removed)
        }
    }
    rec(root, keys)
}

async fn get_data_action(call: Call, user_id_raw: String, scope: Option<String>) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let ns = match require_namespace(&call) {
        Ok(ns) => ns,
        Err(res) => return Ok(res),
    };
    let target_id = super::api_find_user(&call.ctx, &user_id_raw).await?;
    let pool = call.ctx.app.db.default_pool();
    if db::find_user(pool, target_id).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }
    let Some(cd) = db::find_custom_data(pool, target_id, &ns).await? else {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "message": "no data for scope" }),
        )));
    };
    let pscope = GroupScope {
        users: vec![UserId(me), UserId(target_id)],
        ..GroupScope::default()
    };
    let mut perm = Perm::load(&call, &pscope).await?;
    let allowed = perm
        .ask(|p| p.grants(&p.facts.users[&UserId(target_id)], Some(UserId(me)), "read"))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }
    let root: Value = serde_json::from_str(&cd.data_json).expect("custom_data jsonb is valid JSON");
    let keys = scope_keys(scope.as_deref());
    let data = match hash_get_data(&root, &keys) {
        Ok(v) => v.clone(),
        Err(msg) => {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "message": msg }),
            )));
        }
    };
    Ok(call.json(json!({ "data": data })))
}

async fn set_data_action(call: Call, user_id_raw: String, scope: Option<String>) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let ns = match require_namespace(&call) {
        Ok(ns) => ns,
        Err(res) => return Ok(res),
    };
    let target_id = super::api_find_user(&call.ctx, &user_id_raw).await?;
    let pool = call.ctx.app.db.default_pool();
    if db::find_user(pool, target_id).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }
    let pscope = GroupScope {
        users: vec![UserId(me), UserId(target_id)],
        ..GroupScope::default()
    };
    let mut perm = Perm::load(&call, &pscope).await?;
    let allowed = perm
        .ask(|p| {
            let u = &p.facts.users[&UserId(target_id)];
            p.grants(u, Some(UserId(me)), "manage")
                || p.grants(u, Some(UserId(me)), "manage_user_details")
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }
    let now = call.ctx.clock.now_naive();
    let cd = db::find_or_create_custom_data(pool, target_id, &ns, now).await?;
    let Some(data_param) = call.params.value("data").filter(|p| !matches!(p, Param::Null)) else {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "message": "no data specified" }),
        )));
    };
    let data_val = param_to_json(data_param).map_err(Fallback::after_write)?;
    let mut root: Value = serde_json::from_str(&cd.data_json).expect("custom_data jsonb is valid JSON");
    let keys = scope_keys(scope.as_deref());
    let overwrite = match hash_set_data(&mut root, &keys, data_val) {
        Ok(ow) => ow,
        Err(c) => {
            return Ok(call.error(ApiError::Json(
                StatusCode::CONFLICT,
                json!({
                    "conflict_scope": c.conflict_scope,
                    "type_at_conflict": c.type_at_conflict,
                    "value_at_conflict": c.value_at_conflict,
                    "message": "write conflict for custom_data hash",
                }),
            )));
        }
    };
    let encoded = root.to_string();
    db::update_custom_data(pool, cd.id, &encoded, now).await?;
    let stored = hash_get_data(&root, &keys).unwrap_or(&Value::Null).clone();
    let status = if overwrite { StatusCode::OK } else { StatusCode::CREATED };
    Ok(call.enc.render(status, json!({ "data": stored })))
}

async fn delete_data_action(call: Call, user_id_raw: String, scope: Option<String>) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let ns = match require_namespace(&call) {
        Ok(ns) => ns,
        Err(res) => return Ok(res),
    };
    let target_id = super::api_find_user(&call.ctx, &user_id_raw).await?;
    let pool = call.ctx.app.db.default_pool();
    if db::find_user(pool, target_id).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }
    let Some(cd) = db::find_custom_data(pool, target_id, &ns).await? else {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "message": "no data for scope" }),
        )));
    };
    let pscope = GroupScope {
        users: vec![UserId(me), UserId(target_id)],
        ..GroupScope::default()
    };
    let mut perm = Perm::load(&call, &pscope).await?;
    let allowed = perm
        .ask(|p| {
            let u = &p.facts.users[&UserId(target_id)];
            p.grants(u, Some(UserId(me)), "manage")
                || p.grants(u, Some(UserId(me)), "manage_user_details")
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }
    let mut root: Value = serde_json::from_str(&cd.data_json).expect("custom_data jsonb is valid JSON");
    let keys = scope_keys(scope.as_deref());
    let deleted = match hash_delete_data(&mut root, &keys) {
        Ok(v) => v,
        Err(msg) => {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "message": msg }),
            )));
        }
    };
    if root.as_object().is_some_and(Map::is_empty) {
        db::delete_custom_data(pool, cd.id).await?;
    } else {
        // write-safety: the delete is in the other branch
        let encoded = root.to_string();
        db::update_custom_data(pool, cd.id, &encoded, call.ctx.clock.now_naive()).await?;
    }
    Ok(call.json(json!({ "data": deleted })))
}

// ============================================================================
// Comm Messages (`GET /api/v1/comm_messages`)
// ============================================================================

pub async fn comm_messages_index(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, comm_messages_index_action).await
}

async fn comm_messages_index_action(call: Call) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let Some(raw_uid) = call.params.get("user_id").filter(|s| !s.is_empty()) else {
        return Ok(call.error(ApiError::NotFound));
    };
    let target_id = super::api_find_user(&call.ctx, raw_uid).await?;
    let pool = call.ctx.app.db.default_pool();
    if db::find_user(pool, target_id).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }
    let start_time = crate::time_parse::param_try_parse(&call.ctx, call.params.get("start_time")).await?;
    let end_time = crate::time_parse::param_try_parse(&call.ctx, call.params.get("end_time")).await?;

    let root_id = call.ctx.domain_root_account.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(root_id)],
        ..GroupScope::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let (is_site_admin_reader, can_account_view) = perm
        .ask(|p| {
            let sa = p.site_admin();
            let sa_ok = p.grants(p.account(sa), Some(UserId(me)), "read_messages")
                && p.grants(p.account(AccountId(root_id)), Some(UserId(me)), "read");
            let acc_ok = p.account(AccountId(root_id)).settings.truthy("admins_can_view_notifications")
                && p.grants(p.account(AccountId(root_id)), Some(UserId(me)), "view_notifications");
            (sa_ok, acc_ok)
        })
        .await?;

    let filter_ra = if is_site_admin_reader {
        None
    } else if can_account_view {
        Some(root_id)
    } else {
        return Ok(unauthorized(&call));
    };

    let rows = db::list_comm_messages(pool, target_id, filter_ra, start_time, end_time).await?;
    let Some(page) = Page::from_params(&call.params, rows.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let slice = page.slice(&rows);
    let out: Vec<Value> = slice
        .iter()
        .map(|m| {
            let mut obj = Map::new();
            obj.insert("id".into(), m.id.into());
            obj.insert("created_at".into(), Value::String(fmt_time(m.created_at)));
            obj.insert("sent_at".into(), opt_time(m.sent_at));
            obj.insert(
                "workflow_state".into(),
                m.workflow_state.clone().map_or(Value::Null, Value::String),
            );
            obj.insert(
                "from".into(),
                Value::String(
                    m.from
                        .clone()
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "notifications@unknowndomain.example.com".into()),
                ),
            );
            obj.insert(
                "from_name".into(),
                Value::String(
                    m.from_name
                        .clone()
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "Instructure Canvas".into()),
                ),
            );
            obj.insert("to".into(), m.to.clone().map_or(Value::Null, Value::String));
            obj.insert("subject".into(), m.subject.clone().map_or(Value::Null, Value::String));
            obj.insert("body".into(), m.body.clone().map_or(Value::Null, Value::String));
            obj.insert("html_body".into(), m.html_body.clone().map_or(Value::Null, Value::String));
            Value::Object(obj)
        })
        .collect();
    let base = format!("{}/api/v1/comm_messages", call.origin);
    let link = page.link_header(&base, &call.params);
    Ok(api::with_link(call.json(Value::Array(out)), &link))
}

// ============================================================================
// Page Views (`GET /api/v1/users/:user_id/page_views`)
// ============================================================================

pub async fn page_views_index(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| page_views_index_action(call, user_id, false)).await
}

/// `page_views#index` as HTML: `respond_to` has no `html`, so a request that
/// passes the lookup, the refusal and the time checks raises
/// `ActionController::UnknownFormat`.
pub async fn page_views_index_html(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| page_views_index_action(call, user_id, true)).await
}

async fn page_views_index_action(call: Call, user_id_raw: String, html: bool) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    // `api_find(User, params[:user_id])`
    let found = crate::api::find::user_id(pool, call.ctx.domain_root_account.id, Some(me), &user_id_raw).await?;
    let Some(target_id) = found else {
        return Err(Fallback::NOT_FOUND);
    };
    if db::find_user(pool, target_id).await?.is_none() {
        return Err(Fallback::NOT_FOUND);
    }
    let scope = GroupScope {
        users: vec![UserId(me), UserId(target_id)],
        ..GroupScope::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| p.grants(&p.facts.users[&UserId(target_id)], Some(UserId(me)), "view_statistics"))
        .await?;
    if !allowed {
        if html {
            let no_context = crate::page::error_pages::ErrorAt { no_context: true, ..Default::default() };
            return Err(Fallback::unauthorized_at(no_context));
        }
        return Ok(unauthorized(&call));
    }
    let start_time = crate::time_parse::param_try_parse(&call.ctx, call.params.get("start_time")).await?;
    let end_time = crate::time_parse::param_try_parse(&call.ctx, call.params.get("end_time")).await?;
    let now = call.ctx.clock.now_naive();
    let error = if start_time.is_some_and(|st| st > now.into()) {
        Some(("start_time_cannot_be_in_the_future_e91be4a9", "start_time cannot be in the future"))
    } else if matches!((start_time, end_time), (Some(st), Some(et)) if et < st) {
        Some(("end_time_must_be_after_start_time_84398c82", "end_time must be after start_time"))
    } else {
        None
    };
    if let Some((key, default)) = error {
        let message = if html || key.starts_with("end_time") {
            let locale = super::profile_api::effective_locale(&call).await?;
            crate::i18n::t(&locale, key, default, &[])
        } else {
            default.to_string()
        };
        if html {
            let mut res = (StatusCode::BAD_REQUEST, message).into_response();
            super::profile_api::sync_fresh_session(&call, &mut res).await?;
            return Ok(crate::routes::auth::login_redirect::cache_buster(false, res));
        }
        return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({ "error": message }))));
    }
    if html {
        return Err(Fallback::UNKNOWN_FORMAT);
    }

    let allowed_accounts: Option<Vec<i64>> = if me == target_id {
        None
    } else {
        let sa_all = perm
            .ask(|p| {
                let sa = p.account(p.site_admin());
                p.grants(sa, Some(UserId(me)), "view_statistics")
                    || p.grants(sa, Some(UserId(me)), "manage_students")
            })
            .await?;
        if sa_all {
            None
        } else {
            let assoc = db::user_associated_accounts(pool, target_id).await?;
            let acc_ids: Vec<i64> = assoc.into_iter().map(|(id, _)| id).collect();
            let as_scope = GroupScope {
                users: vec![UserId(me)],
                accounts: acc_ids.iter().copied().map(AccountId).collect(),
                ..GroupScope::default()
            };
            let mut aperm = Perm::load(&call, &as_scope).await?;
            let visible = aperm
                .ask(|p| {
                    acc_ids
                        .iter()
                        .copied()
                        .filter(|&aid| {
                            let a = p.account(AccountId(aid));
                            p.grants(a, Some(UserId(me)), "view_statistics")
                                || p.grants(a, Some(UserId(me)), "manage_students")
                        })
                        .collect::<Vec<_>>()
                })
                .await?;
            Some(visible)
        }
    };

    let per_page = call
        .params
        .get("per_page")
        .map_or(10, api::paginate::ruby_to_i)
        .clamp(1, PAGE_VIEWS_MAX_PER_PAGE);
    // `api_v1_user_page_views_url(url_options)`: the raw start/end that
    // parsed, which `Api.paginate` then repeats from the request's query
    let mut base = format!("{}/api/v1/users/{}/page_views", call.origin, canvas_core::id::GlobalId(target_id).to_param());
    let url_opts: Vec<String> = [("end_time", end_time.is_some()), ("start_time", start_time.is_some())]
        .into_iter()
        .filter_map(|(k, parsed)| {
            let raw = call.params.get(k).filter(|_| parsed)?;
            Some(format!("{k}={}", crate::api::params::cgi_escape(raw)))
        })
        .collect();
    if !url_opts.is_empty() {
        base.push('?');
        base.push_str(&url_opts.join("&"));
    }
    let (rows, link) = if canvas_db::audit_rows::page_views_pv4(pool).await? {
        let result = crate::routes::page_views::pv4::fetch(
            &call, target_id, allowed_accounts.is_some().then_some(me), start_time, end_time,
            per_page, call.params.get("page"),
        ).await?;
        let batch = match result {
            Ok(batch) => batch,
            Err(res) => return Ok(res),
        };
        let link = batch.links(&call, &base, per_page);
        (batch.rows, link)
    } else {
        let current: i64 = match call.params.get("page") {
            None | Some("") => 1,
            Some(p) => {
                let n = api::paginate::ruby_to_i(p);
                if n < 1 {
                    return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
                }
                n
            }
        };
        let offset = (current - 1).saturating_mul(per_page);
        let mut rows = db::list_page_views(
            pool,
            target_id,
            start_time,
            end_time,
            allowed_accounts.as_deref(),
            offset,
            per_page + 1,
        )
        .await?;
        let has_next = rows.len() as i64 > per_page;
        rows.truncate(per_page as usize);

        let link = link_header_no_total(&base, &call.params, current, per_page, has_next, !rows.is_empty());
        (rows, link)
    };

    let dk_ids: Vec<i64> = rows.iter().filter_map(|r| r.developer_key_id).collect();
    let dk_map: HashMap<i64, Option<String>> =
        db::developer_key_names(pool, &dk_ids).await?.into_iter().collect();

    let out: Vec<Value> = rows
        .iter()
        .map(|pv| {
            let app_name = pv.developer_key_id.map(|id| match dk_map.get(&id) {
                Some(Some(name)) => Value::String(name.clone()),
                Some(None) => Value::Null,
                None => Value::String(id.to_string()),
            });
            let mut m = Map::new();
            m.insert("session_id".into(), pv.session_id.clone().map_or(Value::Null, Value::String));
            m.insert("url".into(), pv.url.clone().map_or(Value::Null, Value::String));
            m.insert("context_type".into(), pv.context_type.clone().map_or(Value::Null, Value::String));
            m.insert("asset_type".into(), pv.asset_type.clone().map_or(Value::Null, Value::String));
            m.insert("controller".into(), pv.controller.clone().map_or(Value::Null, Value::String));
            m.insert("action".into(), pv.action.clone().map_or(Value::Null, Value::String));
            m.insert(
                "interaction_seconds".into(),
                pv.interaction_seconds.map_or(Value::Null, |v| json!(v)),
            );
            m.insert("created_at".into(), Value::String(fmt_time(pv.created_at)));
            m.insert("updated_at".into(), Value::String(fmt_time(pv.updated_at)));
            m.insert(
                "developer_key_id".into(),
                pv.developer_key_id.map_or(Value::Null, Into::into),
            );
            m.insert("user_request".into(), pv.user_request.map_or(Value::Null, Value::Bool));
            m.insert("render_time".into(), pv.render_time.map_or(Value::Null, |v| json!(v)));
            m.insert("user_agent".into(), pv.user_agent.clone().map_or(Value::Null, Value::String));
            m.insert(
                "asset_user_access_id".into(),
                pv.asset_user_access_id.map_or(Value::Null, Into::into),
            );
            m.insert("participated".into(), pv.participated.map_or(Value::Null, Value::Bool));
            m.insert("summarized".into(), pv.summarized.map_or(Value::Null, Value::Bool));
            m.insert("http_method".into(), pv.http_method.clone().map_or(Value::Null, Value::String));
            m.insert("remote_ip".into(), pv.remote_ip.clone().map_or(Value::Null, Value::String));
            m.insert("id".into(), Value::String(pv.request_id.clone()));
            m.insert("contributed".into(), Value::Bool(false));
            let mut links = Map::new();
            links.insert("user".into(), pv.user_id.into());
            links.insert("context".into(), pv.context_id.map_or(Value::Null, Into::into));
            links.insert("asset".into(), pv.asset_id.map_or(Value::Null, Into::into));
            links.insert("real_user".into(), pv.real_user_id.map_or(Value::Null, Into::into));
            links.insert("account".into(), pv.account_id.map_or(Value::Null, Into::into));
            m.insert("links".into(), Value::Object(links));
            m.insert("app_name".into(), app_name.unwrap_or(Value::Null));
            Value::Object(m)
        })
        .collect();

    Ok(api::with_link(call.json(Value::Array(out)), &link))
}

fn link_header_no_total(
    base_url: &str,
    params: &api::Params,
    current: i64,
    per_page: i64,
    has_next: bool,
    has_rows: bool,
) -> String {
    let mut prefix = format!("{base_url}{}", if base_url.contains('?') { '&' } else { '?' });
    let q = params.to_query(&["page", "per_page", "access_token", "api_key"]);
    if !q.is_empty() {
        prefix.push_str(&q);
        prefix.push('&');
    }
    let mut parts = Vec::new();
    parts.push(format!("<{prefix}page={current}&per_page={per_page}>; rel=\"current\""));
    if has_next {
        parts.push(format!("<{prefix}page={}&per_page={per_page}>; rel=\"next\"", current + 1));
    }
    if current > 1 {
        parts.push(format!("<{prefix}page={}&per_page={per_page}>; rel=\"prev\"", current - 1));
    }
    parts.push(format!("<{prefix}page=1&per_page={per_page}>; rel=\"first\""));
    if !has_next && (current == 1 || has_rows) {
        parts.push(format!("<{prefix}page={current}&per_page={per_page}>; rel=\"last\""));
    }
    parts.join(",")
}

// ============================================================================
// MessagesController#html_message (`GET /users/:user_id/messages/:message_id/html_message`)
// ============================================================================

pub async fn html_message(
    State(app): State<AppState>,
    Path((user_id, message_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| html_message_action(call, user_id, message_id)).await
}

async fn html_message_action(call: Call, user_id_raw: String, message_id_raw: String) -> Outcome {
    let me = super::require_session_user(&call).await?;
    let target_id = super::api_find_user(&call.ctx, &user_id_raw).await?;
    let msg_id = super::find_id(&message_id_raw)?;
    let pool = call.ctx.app.db.default_pool();
    let scope = GroupScope {
        users: vec![UserId(me)],
        ..GroupScope::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| p.grants(p.account(p.site_admin()), Some(UserId(me)), "read_messages"))
        .await?;
    if !allowed {
        let locale = super::profile_api::effective_locale(&call).await?;
        let msg = crate::i18n::t(
            &locale,
            "application.errors.permission_denied",
            "You don't have permission to access that page",
            &[],
        );
        return crate::routes::auth::session_cookie::flash_redirect(
            &call.ctx,
            &format!("{}/", call.origin),
            "error",
            &msg,
            false,
        );
    }
    let Some(html_opt) = db::find_user_message_html(pool, target_id, msg_id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let body = match html_opt {
        // The sanitizer escapes literal template delimiters in the body.
        Some(html) if !html.trim().is_empty() => crate::user_content::sanitize(&html)?,
        _ => "\n<span style=\"color: rgb(34, 34, 34); font-family: 'Helvetica Neue', Helvetica, Arial, sans-serif; font-size: 12px;\">\nThe HTML version of this message was not created nor sent\n</span>".to_string(),
    };
    let mut res = (StatusCode::OK, body).into_response();
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    super::profile_api::sync_fresh_session(&call, &mut res).await?;
    Ok(crate::routes::auth::login_redirect::cache_buster(false, res))
}

// ============================================================================
// MessagesController#create (`POST /users/:user_id/messages`)
// ============================================================================

pub async fn create_message(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    let (parts, body) = req.into_parts();
    let req = Request::from_parts(parts.clone(), body);
    api::serve_json(app, req, move |call| create_message_action(call, user_id, xhr, parts)).await
}

async fn create_message_action(call: Call, user_id_raw: String, xhr: bool, parts: axum::http::request::Parts) -> Outcome {
    let json = api::format::request_formats(&parts.headers, api::format::Format::None).first() == Some(&"json");
    if json && call.ctx.login.is_none() {
        return Ok(call.error(api::ApiError::Unauthenticated));
    }
    let me = super::require_session_user(&call).await?;
    let pool = call.ctx.app.db.default_pool();
    let scope = GroupScope {
        users: vec![UserId(me)],
        ..GroupScope::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| p.grants(p.account(p.site_admin()), Some(UserId(me)), "read_messages"))
        .await?;
    if !allowed && json {
        return Ok(super::unauthorized(&call));
    }
    if !allowed {
        let locale = super::profile_api::effective_locale(&call).await?;
        let msg = crate::i18n::t(
            &locale,
            "application.errors.permission_denied",
            "You don't have permission to access that page",
            &[],
        );
        return crate::routes::auth::session_cookie::flash_redirect(
            &call.ctx,
            &format!("{}/", call.origin),
            "error",
            &msg,
            false,
        );
    }
    let target_id = super::api_find_user(&call.ctx, &user_id_raw).await?;
    if db::find_user(pool, target_id).await?.is_none() {
        return Err(Fallback::NOT_FOUND);
    }
    let secure_id = call.params.get("secure_id").unwrap_or("");
    let message_id = call.params.get("message_id").map(crate::api::paginate::ruby_to_i).unwrap_or(0);
    let valid_hex = !secure_id.is_empty() && secure_id.bytes().all(|b| b.is_ascii_hexdigit());
    if valid_hex && message_id > 0 {
        let mid_str = message_id.to_string();
        let hmac_ok = call.ctx.app.encryption_keys.iter().any(|key| {
            let full = super::profile_api::hmac_sha1_hex(key.as_bytes(), mid_str.as_bytes());
            if secure_id.len() == 16 {
                secure_id == &full[..16]
            } else {
                secure_id == full
            }
        });
        if hmac_ok {
            Box::pin(super::incoming::handle(&call, &parts, message_id)).await?;
        }
    }
    let mut res = StatusCode::OK.into_response();
    res.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(if json { "application/json" } else { "text/html" }));
    let mut res = crate::routes::auth::login_redirect::cache_buster(xhr, res);
    super::profile_api::sync_fresh_session(&call, &mut res).await?;
    Ok(res)
}
