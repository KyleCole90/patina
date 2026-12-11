//! `AccountCalendarsApiController` (`app/controllers/account_calendars_api_controller.rb`).
//! - `GET  /api/v1/account_calendars` (`index`)
//! - `GET  /api/v1/account_calendars/{account_id}` (`show`)
//! - `PUT  /api/v1/account_calendars/{account_id}` (`update`)
//! - `GET  /api/v1/accounts/{account_id}/account_calendars` (`all_calendars`)
//! - `PUT  /api/v1/accounts/{account_id}/account_calendars` (`bulk_update`)
//! - `GET  /api/v1/accounts/{account_id}/visible_calendars_count` (`visible_calendars_count`)

use std::collections::{HashMap, HashSet};

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::calendar_rows::{self as cdb, AccountCalRow};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, UserId};
use serde_json::{Map, Value, json};

use super::json::account_calendar_json;
use super::{
    CalPerm, Outcome, ensure_single_shard, icu_ranks, invalid_page, parse_id,
    require_user, unauthorized,
};
use crate::AppState;
use crate::api::params::Param;
use crate::api::{self, ApiError, Call, Fallback, Page};
use crate::routes::courses::{accept_language, english};

pub async fn index(State(app): State<AppState>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| index_action(call, lang)).await
}

pub async fn show(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| show_action(call, account_id, lang)).await
}

pub async fn update(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| update_action(call, account_id, lang)).await
}

pub async fn all_calendars(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        all_calendars_action(call, account_id, lang)
    })
    .await
}

pub async fn visible_calendars_count(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        visible_calendars_count_action(call, account_id, lang)
    })
    .await
}

/// `PUT /api/v1/accounts/:account_id/account_calendars` takes a JSON array body,
/// which `api::serve_json_any` files under `_json`.
pub async fn bulk_update(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json_any(app, req, move |call| {
        bulk_update_action(call, account_id, lang)
    })
    .await
}

async fn find_active_account(call: &Call, raw: &str) -> Result<Result<AccountCalRow, Response>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let id = match raw {
        "self" => call.ctx.domain_root_account.id,
        "site_admin" => crate::site_admin::id(&call.ctx).await?,
        "default" => crate::site_admin::default_id(&call.ctx).await?,
        other => parse_id(other)?,
    };
    let Some(acct) = cdb::account_cal_by_id(pool, id).await? else {
        return Ok(Err(call.error(ApiError::NotFound)));
    };
    if acct.workflow_state != "active" {
        return Ok(Err(call.error(ApiError::NotFound)));
    }
    Ok(Ok(acct))
}

fn search_term_too_short(call: &Call) -> Response {
    call.error(ApiError::Json(
        StatusCode::BAD_REQUEST,
        json!({
            "errors": [{
                "field": "search_term",
                "code": "invalid",
                "message": "2 or more characters is required"
            }]
        }),
    ))
}

async fn render_account_calendars(
    call: &Call,
    user_id: i64,
    accounts: &[AccountCalRow],
    include_sub_account_count: bool,
) -> Result<Vec<Value>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let acct_ids: Vec<i64> = accounts.iter().map(|a| a.id).collect();
    let sub_counts: HashMap<i64, i64> = if include_sub_account_count {
        cdb::sub_account_counts(pool, &acct_ids)
            .await?
            .into_iter()
            .collect()
    } else {
        HashMap::new()
    };
    let scope = GroupScope {
        users: vec![UserId(user_id)],
        accounts: acct_ids.iter().copied().map(AccountId).collect(),
        ..GroupScope::default()
    };
    let mut perm = CalPerm::load(call, &scope).await?;
    let can_create_map: HashMap<i64, bool> = perm
        .ask(|p| {
            acct_ids
                .iter()
                .map(|&aid| {
                    let ok = p
                        .facts
                        .accounts
                        .get(&AccountId(aid))
                        .is_some_and(|a| p.grants(a, Some(UserId(user_id)), "manage_account_calendar_events"));
                    (aid, ok)
                })
                .collect()
        })
        .await?;

    let mut out = Vec::with_capacity(accounts.len());
    for a in accounts {
        let can_create = can_create_map.get(&a.id).copied().unwrap_or(false);
        let sub_cnt = if include_sub_account_count {
            Some(sub_counts.get(&a.id).copied().unwrap_or(0))
        } else {
            None
        };
        out.push(account_calendar_json(a, can_create, sub_cnt));
    }
    Ok(out)
}

async fn index_action(call: Call, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let user_id = match require_user(&call)? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    ensure_single_shard(&call).await?;
    let pool = call.ctx.app.db.default_pool();
    let mut accounts = cdb::user_all_account_calendars(pool, user_id).await?;
    if let Some(term) = call.params.get("search_term").filter(|s| !s.trim().is_empty()) {
        if term.chars().count() < 2 {
            return Ok(search_term_too_short(&call));
        }
        let needle = term.to_lowercase();
        accounts.retain(|a| {
            a.name
                .as_deref()
                .unwrap_or("")
                .to_lowercase()
                .contains(&needle)
        });
    }
    // Sort by ICU collation key of name
    let names: Vec<String> = accounts
        .iter()
        .map(|a| a.name.as_deref().unwrap_or("").to_string())
        .collect();
    let ranks = icu_ranks(pool, &names).await?;
    let mut keyed: Vec<(usize, AccountCalRow)> = ranks.into_iter().zip(accounts).collect();
    keyed.sort_by_key(|(r, _)| *r);
    let sorted: Vec<AccountCalRow> = keyed.into_iter().map(|(_, a)| a).collect();

    let total = sorted.len();
    let Some(page) = Page::from_params(&call.params, total) else {
        return Ok(invalid_page(&call));
    };
    let slice = page.slice(&sorted);
    let rendered = render_account_calendars(&call, user_id, slice, false).await?;
    let base = format!("{}/api/v1/account_calendars", call.origin);
    let link = page.link_header(&base, &call.params);
    let mut body = Map::new();
    body.insert("account_calendars".into(), Value::Array(rendered));
    body.insert("total_results".into(), json!(total));
    Ok(api::with_link(call.json(Value::Object(body)), &link))
}

async fn show_action(call: Call, raw_account: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let user_id = match require_user(&call)? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    ensure_single_shard(&call).await?;
    let account = match find_active_account(&call, &raw_account).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    let scope = GroupScope {
        users: vec![UserId(user_id)],
        accounts: vec![AccountId(account.id)],
        ..GroupScope::default()
    };
    let mut perm = CalPerm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| {
            p.grants(
                p.account(AccountId(account.id)),
                Some(UserId(user_id)),
                "view_account_calendar_details",
            )
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }
    let mut list = render_account_calendars(&call, user_id, &[account], false).await?;
    Ok(call.json(list.pop().unwrap()))
}

async fn update_action(call: Call, raw_account: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let user_id = match require_user(&call)? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    ensure_single_shard(&call).await?;
    let account = match find_active_account(&call, &raw_account).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    let scope = GroupScope {
        users: vec![UserId(user_id)],
        accounts: vec![AccountId(account.id)],
        ..GroupScope::default()
    };
    let mut perm = CalPerm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| {
            p.grants(
                p.account(AccountId(account.id)),
                Some(UserId(user_id)),
                "manage_account_calendar_visibility",
            )
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }
    let new_visible = call
        .params
        .has("visible")
        .then(|| call.params.boolean("visible"));
    let new_sub_type = call.params.has("auto_subscribe").then(|| {
        if call.params.boolean("auto_subscribe") {
            "auto"
        } else {
            "manual"
        }
    });
    let changed = new_visible.is_some_and(|v| v != account.account_calendar_visible)
        || new_sub_type.is_some_and(|s| s != account.account_calendar_subscription_type);
    let updated = if changed {
        let pool = call.ctx.app.db.default_pool();
        cdb::update_account_calendar(
            pool,
            account.id,
            new_visible,
            new_sub_type,
            call.ctx.clock.now_naive(),
        )
        .await?
    } else {
        account
    };
    let mut list = render_account_calendars(&call, user_id, &[updated], false).await?;
    Ok(call.json(list.pop().unwrap()))
}

async fn all_calendars_action(call: Call, raw_account: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let user_id = match require_user(&call)? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    ensure_single_shard(&call).await?;
    let account = match find_active_account(&call, &raw_account).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    let scope = GroupScope {
        users: vec![UserId(user_id)],
        accounts: vec![AccountId(account.id)],
        ..GroupScope::default()
    };
    let mut perm = CalPerm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| {
            p.grants(
                p.account(AccountId(account.id)),
                Some(UserId(user_id)),
                "manage_account_calendar_visibility",
            )
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let filter = call.params.get("filter").filter(|s| !s.trim().is_empty());
    if let Some(f) = filter {
        if f != "visible" && f != "hidden" {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "errors": "Expected filter param to be one of: visible, hidden" }),
            )));
        }
    }
    let search_term = call
        .params
        .get("search_term")
        .filter(|s| !s.trim().is_empty());
    if let Some(term) = search_term {
        if term.chars().count() < 2 {
            return Ok(search_term_too_short(&call));
        }
    }

    let pool = call.ctx.app.db.default_pool();
    let accounts: Vec<AccountCalRow> = if search_term.is_some() || filter.is_some() {
        let mut ids = vec![account.id];
        ids.extend(cdb::sub_account_ids_recursive(pool, account.id).await?);
        let vis_filter = filter.map(|f| f == "visible");
        let rows = cdb::search_active_accounts(pool, &ids, vis_filter, search_term).await?;
        sort_accounts_by_name_id(pool, rows).await?
    } else {
        let subs = sort_accounts_by_name_id(pool, cdb::direct_sub_accounts(pool, account.id).await?).await?;
        let mut all = Vec::with_capacity(1 + subs.len());
        all.push(account.clone());
        all.extend(subs);
        all
    };

    let Some(page) = Page::from_params(&call.params, accounts.len()) else {
        return Ok(invalid_page(&call));
    };
    let slice = page.slice(&accounts);
    let rendered = render_account_calendars(&call, user_id, slice, true).await?;
    let base = format!(
        "{}/api/v1/accounts/{raw_account}/account_calendars",
        call.origin
    );
    let link = page.link_header(&base, &call.params);
    Ok(api::with_link(call.json(Value::Array(rendered)), &link))
}

async fn sort_accounts_by_name_id(
    pool: &canvas_db::PgPool,
    accounts: Vec<AccountCalRow>,
) -> Result<Vec<AccountCalRow>, Fallback> {
    let names: Vec<String> = accounts
        .iter()
        .map(|a| a.name.as_deref().unwrap_or("").to_string())
        .collect();
    let ranks = icu_ranks(pool, &names).await?;
    let mut keyed: Vec<(usize, i64, AccountCalRow)> = ranks
        .into_iter()
        .zip(accounts)
        .map(|(r, a)| {
            let id = a.id;
            (r, id, a)
        })
        .collect();
    keyed.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    Ok(keyed.into_iter().map(|(_, _, a)| a).collect())
}

async fn visible_calendars_count_action(
    call: Call,
    raw_account: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let user_id = match require_user(&call)? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    ensure_single_shard(&call).await?;
    let account = match find_active_account(&call, &raw_account).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    let scope = GroupScope {
        users: vec![UserId(user_id)],
        accounts: vec![AccountId(account.id)],
        ..GroupScope::default()
    };
    let mut perm = CalPerm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| {
            p.grants(
                p.account(AccountId(account.id)),
                Some(UserId(user_id)),
                "manage_account_calendar_visibility",
            )
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }
    let pool = call.ctx.app.db.default_pool();
    let mut ids = vec![account.id];
    ids.extend(cdb::sub_account_ids_recursive(pool, account.id).await?);
    let visible = cdb::search_active_accounts(pool, &ids, Some(true), None).await?;
    Ok(call.json(json!({ "count": visible.len() })))
}

async fn bulk_update_action(
    call: Call,
    raw_account: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let user_id = match require_user(&call)? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    ensure_single_shard(&call).await?;
    let account = match find_active_account(&call, &raw_account).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    let scope = GroupScope {
        users: vec![UserId(user_id)],
        accounts: vec![AccountId(account.id)],
        ..GroupScope::default()
    };
    let mut perm = CalPerm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| {
            p.grants(
                p.account(AccountId(account.id)),
                Some(UserId(user_id)),
                "manage_account_calendar_visibility",
            )
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    // `params.permit(_json: %i[id visible auto_subscribe]).to_h[:_json]`:
    // non-hash entries are dropped when permitting an array of hashes.
    let items: Vec<&indexmap::IndexMap<String, Param>> = match call.params.value("_json") {
        Some(Param::List(list)) => list
            .iter()
            .filter_map(|p| match p {
                Param::Hash(h) => Some(h),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    if items.is_empty() {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "errors": "Expected array of objects" }),
        )));
    }
    let mut parsed_items: Vec<(i64, Option<bool>, Option<bool>)> = Vec::with_capacity(items.len());
    let mut seen_ids: HashSet<i64> = HashSet::new();
    let mut seen_raw: HashSet<String> = HashSet::new();
    for obj in items {
        let Some(raw_id) = obj.get("id") else {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "errors": "Missing key(s)" }),
            )));
        };
        let raw_val = raw_id.to_json();
        let raw_key = raw_val.to_string();
        if !seen_raw.insert(raw_key) {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "errors": "Duplicate IDs" }),
            )));
        }
        let id = match &raw_val {
            Value::Number(n) => n.as_i64().unwrap_or(0),
            Value::String(s) => api::paginate::ruby_to_i(s),
            _ => 0,
        };
        seen_ids.insert(id);
        let vis = obj.get("visible").map(Param::to_json).as_ref().and_then(json_to_opt_bool);
        let auto = obj.get("auto_subscribe").map(Param::to_json).as_ref().and_then(json_to_opt_bool);
        parsed_items.push((id, vis, auto));
    }

    let pool = call.ctx.app.db.default_pool();
    let mut allowed_ids: HashSet<i64> = cdb::sub_account_ids_recursive(pool, account.id)
        .await?
        .into_iter()
        .collect();
    allowed_ids.insert(account.id);
    if !seen_ids.iter().all(|id| allowed_ids.contains(id)) {
        return Ok(unauthorized(&call));
    }

    let mut enable_vis = Vec::new();
    let mut disable_vis = Vec::new();
    let mut enable_auto = Vec::new();
    let mut disable_auto = Vec::new();
    for (id, vis, auto) in &parsed_items {
        match vis {
            Some(true) => enable_vis.push(*id),
            Some(false) => disable_vis.push(*id),
            None => {}
        }
        match auto {
            Some(true) => enable_auto.push(*id),
            Some(false) => disable_auto.push(*id),
            None => {}
        }
    }
    cdb::bulk_update_account_calendars_visible(pool, &enable_vis, true).await?;
    cdb::bulk_update_account_calendars_visible(pool, &disable_vis, false).await?;
    cdb::bulk_update_account_calendars_subscription(pool, &enable_auto, "auto").await?;
    cdb::bulk_update_account_calendars_subscription(pool, &disable_auto, "manual").await?;

    let count = seen_ids.len();
    let msg = if count == 1 {
        "Updated 1 account".to_string()
    } else {
        format!("Updated {count} accounts")
    };
    Ok(call.json(json!({ "message": msg })))
}

fn json_to_opt_bool(v: &Value) -> Option<bool> {
    match v {
        Value::Null => None,
        Value::Bool(b) => Some(*b),
        Value::Number(n) => Some(n.as_i64().unwrap_or(0) != 0),
        Value::String(s) => Some(match s.to_ascii_lowercase().as_str() {
            "yes" | "y" | "true" | "t" | "on" | "1" => true,
            "no" | "n" | "false" | "f" | "off" | "0" => false,
            other => api::paginate::ruby_to_i(other) != 0,
        }),
        _ => Some(false),
    }
}
