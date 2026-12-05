//! `RateLimitingSettingsController` (7 routes):
//! - `GET /accounts/{account_id}/rate_limiting` (`index` HTML)
//! - `GET /accounts/{account_id}/rate_limiting_settings` (`index` HTML & JSON)
//! - `POST /accounts/{account_id}/rate_limiting_settings` (`create`)
//! - `GET /accounts/{account_id}/rate_limiting_settings/{id}` (`show`)
//! - `PUT /accounts/{account_id}/rate_limiting_settings/{id}` (`update`)
//! - `PATCH /accounts/{account_id}/rate_limiting_settings/{id}` (`update`)
//! - `DELETE /accounts/{account_id}/rate_limiting_settings/{id}` (`destroy`)

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use canvas_db::accounts_rows as adb;
use canvas_db::auth_admin_rows::{self as rl_db, OAuthClientConfigRow};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, UserId};
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page, Param};
use crate::page::error_pages::ErrorAt;
use crate::page::{self, AccountShell, Crumb, Page as HtmlPage, Req, Shell};
use crate::redirect;
use crate::routes::accounts::{Outcome, Perm, accept_language, english, resolve_account, strip_json};

const CLIENT_TYPES: &[&str] = &[
    "custom",
    "product",
    "client_id",
    "lti_advantage",
    "service_user_key",
    "token",
    "user",
    "tool",
    "session",
    "ip",
];

const CUSTOM_THROTTLE_CLIENT_TYPES: &[&str] = &[
    "custom",
    "product",
    "client_id",
    "lti_advantage",
    "service_user_key",
    "token",
];

fn masked_identifier(identifier: &str) -> String {
    if identifier.len() <= 8 {
        return identifier.to_string();
    }
    let chars: Vec<char> = identifier.chars().collect();
    if chars.len() <= 8 {
        return identifier.to_string();
    }
    let start: String = chars[..4].iter().collect();
    let end: String = chars[chars.len() - 4..].iter().collect();
    format!("{start}...{end}")
}

fn iso8601(dt: NaiveDateTime) -> String {
    dt.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

fn serialize_config(row: &OAuthClientConfigRow) -> Value {
    json!({
        "id": row.id.to_string(),
        "identifier_type": row.client_type,
        "identifier_value": row.identifier,
        "masked_identifier": masked_identifier(&row.identifier),
        "rate_limit": row.throttle_high_water_mark,
        "outflow_rate": row.throttle_outflow,
        "client_name": row.client_name,
        "comment": row.comment,
        "created_at": iso8601(row.created_at),
        "updated_at": iso8601(row.updated_at),
        "updated_by": row.updated_by_name,
    })
}

fn wants_json(req: &Request) -> bool {
    let path = req.uri().path();
    if path.ends_with(".json") {
        return true;
    }
    req.headers()
        .get(axum::http::header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|a| {
            let first = a.split(',').next().unwrap_or("").trim();
            first.starts_with("application/json") || first.starts_with("text/json")
        })
}

pub async fn index(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    if wants_json(&req) {
        let lang = accept_language(&req);
        api::serve(app, req, move |call| index_json_action(call, account_id, lang)).await
    } else {
        crate::routes::auth::login_redirect::serve_user(app, req, move |req| {
            index_html_page(req, account_id)
        })
        .await
    }
}

pub async fn show(
    State(app): State<AppState>,
    Path((account_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| show_action(call, account_id, id, lang)).await
}

pub async fn create(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| create_action(call, account_id, lang)).await
}

pub async fn update(
    State(app): State<AppState>,
    Path((account_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| update_action(call, account_id, id, lang)).await
}

pub async fn destroy(
    State(app): State<AppState>,
    Path((account_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| destroy_action(call, account_id, id, lang)).await
}

async fn index_html_page(mut req: Req, account_id_raw: String) -> Result<Response, Fallback> {
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let l = shell.locale.as_str();
    let pool = req.ctx.app.db.default_pool();
    // `get_context`: `api_find(Account.active, ...)`
    let account_id = crate::api::find::account_id(&req.ctx, &account_id_raw)
        .await?
        .ok_or_else(|| Fallback::not_found_at(ErrorAt::default()))?;
    let Some(account) = adb::find_account(pool, account_id).await? else {
        return Err(Fallback("rate_limiting account not found"));
    };
    let me = req.ctx.login.as_ref().map(|l| l.user.id);
    let site_admin_id = canvas_db::accounts::special(pool, "site_admin")
        .await?
        .map(|a| a.id);
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        accounts: vec![AccountId(account.id)],
        ..Default::default()
    };
    let mut facts_accounts = scope.accounts.clone();
    if let Some(sa) = site_admin_id {
        facts_accounts.push(AccountId(sa));
    }
    facts_accounts.push(AccountId(req.ctx.domain_root_account.id));
    let scope = GroupScope { accounts: facts_accounts, ..scope };
    let facts = canvas_policy::enrollment_facts::load_groups(pool, &scope).await?;
    let mut flags = crate::policy_flags::PolicyFlags::new(&req.ctx.app.flags);
    let flag_env = canvas_flags::Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id,
        domain_root_account_id: Some(req.ctx.domain_root_account.id),
        local: req.ctx.app.test_mode,
    };
    let now = req.ctx.clock.now_naive();
    let (can_manage_acct, can_manage_rl) = flags
        .settle(&flag_env, |features| {
            let p = canvas_policy::Policy::new(&facts, features, now);
            let acct = p.account(AccountId(account.id));
            (
                p.grants(acct, me.map(UserId), "manage_account_settings"),
                p.grants(acct, me.map(UserId), "manage_rate_limiting"),
            )
        })
        .await?;
    if !can_manage_acct {
        // the 401 page for `self` or a padded id differs from Rails' (title, cache headers)
        if account_id_raw != account.id.to_string() {
            return Err(Fallback("rate_limiting unauthorized for a non-canonical account id"));
        }
        let title = crate::i18n::t(l, "shared.unauthorized.titles.unauthorized_action", "Unauthorized", &[]);
        let h1 = crate::redirect::html_escape(&crate::i18n::t_inferred(l, "Access Denied", &[]));
        let msg = crate::redirect::html_escape(&crate::i18n::t_inferred(l, "You don't have access to view this resource.", &[]));
        let acct_shell = AccountShell::load(&req, &shell, account.id, &[]).await?;
        let mut p = acct_shell.page(HtmlPage {
            title: Some(title),
            body_classes: vec!["full-width"],
            js_env_from_view: true,
            content: format!(
                "<div id=\"unauthorized_message\" class=\"ic-Error-page\">\n\
                 <img class=\"ic-Error-img\" role=\"presentation\" alt=\"\" aria-hidden=\"true\" src=\"/images/401_permissions.svg\">\n\
                 <h1>{h1}</h1>\n\
                 <p>{msg}</p>\n\
                 </div>"
            ),
            ..HtmlPage::default()
        });
        p.crumbs.clear();
        p.crumb_ids.clear();
        p.tabs = None;
        let mut res = page::render(&req, &shell, p).await?;
        *res.status_mut() = StatusCode::UNAUTHORIZED;
        res.headers_mut().insert(
            axum::http::header::CACHE_CONTROL,
            axum::http::HeaderValue::from_static("no-store"),
        );
        return Ok(res);
    }
    if !can_manage_rl {
        return Ok(redirect::found(&format!("{}/accounts/{}", req.base_url(), account.id)));
    }
    let is_site_admin = site_admin_id == Some(account.id);
    let is_root_account = account.parent_account_id.is_none();
    let account_shell = if is_site_admin {
        AccountShell::load_site_admin(&req, &shell, &[]).await?
    } else {
        AccountShell::load(&req, &shell, account.id, &[]).await?
    };
    let mut env = Map::new();
    env.insert(
        "ACCOUNT".into(),
        json!({
            "id": account.id,
            "site_admin": is_site_admin,
            "root_account": is_root_account,
        }),
    );
    let page_title = crate::i18n::t(l, "rate_limiting_settings.index.page_title", "Rate Limiting", &[]);
    let crumb_lbl = crate::i18n::t(l, "crumbs.rate_limiting", "Rate Limiting", &[]);
    let h1 = crate::redirect::html_escape(&crate::i18n::t(
        l,
        "rate_limiting_settings.index.page_header_title",
        "Rate Limiting Settings",
        &[],
    ));
    let page = account_shell.page(HtmlPage {
        title: Some(page_title),
        active_tab: Some("rate_limiting"),
        crumbs: vec![Crumb::text(crumb_lbl)],
        js_bundles: vec!["rate_limiting_settings"],
        env,
        content: format!("<h1 class='screenreader-only'>{h1}</h1>\n\n<div id=\"rate_limiting_settings_mount\"></div>"),
        ..HtmlPage::default()
    });
    page::render(&req, &shell, page).await
}

/// Checks `require_user`, `require_account_management`, and `manage_rate_limiting` for JSON endpoints.
async fn authorize_json(
    call: &Call,
    account_id_raw: &str,
    lang: Option<&str>,
) -> Result<Result<(i64, i64), Response>, Fallback> {
    english(call, lang).await?;
    let Some(login) = call.ctx.login.as_ref() else {
        return Ok(Err(call.error(ApiError::Unauthenticated)));
    };
    let account = match resolve_account(call, strip_json(account_id_raw)).await? {
        Ok(a) => a,
        Err(res) => return Ok(Err(res)),
    };
    let me = login.user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(account.id)],
        ..Default::default()
    };
    let mut perm = Perm::load(call, &scope).await?;
    let (can_acct_mgmt, can_rl) = perm
        .ask(|p| {
            let acct = p.account(AccountId(account.id));
            (
                p.grants(acct, Some(UserId(me)), "manage_account_settings"),
                p.grants(acct, Some(UserId(me)), "manage_rate_limiting"),
            )
        })
        .await?;
    if !can_acct_mgmt {
        return Ok(Err(call.error(ApiError::Unauthorized)));
    }
    if !can_rl {
        return Ok(Err(call.enc.render(
            StatusCode::FORBIDDEN,
            json!({ "error": "Permission denied" }),
        )));
    }
    Ok(Ok((account.id, me)))
}

async fn index_json_action(call: Call, account_id_raw: String, lang: Option<String>) -> Outcome {
    let (account_id, _) = match authorize_json(&call, &account_id_raw, lang.as_deref()).await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };
    let order_by = call.params.get("order_by").unwrap_or("created_at");
    let asc = call
        .params
        .get("direction")
        .is_some_and(|d| d.eq_ignore_ascii_case("asc"));
    let rows = rl_db::list_oauth_client_configs(
        call.ctx.app.db.default_pool(),
        account_id,
        order_by,
        asc,
    )
    .await?;
    let Some(page) = Page::from_params(&call.params, rows.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let out: Vec<Value> = page.slice(&rows).iter().map(serialize_config).collect();
    let base = format!("{}/accounts/{account_id}/rate_limiting_settings", call.origin);
    let link = page.link_header(&base, &call.params);
    Ok(api::with_link(call.json(Value::Array(out)), &link))
}

async fn find_config(
    pool: &canvas_db::PgPool,
    account_id: i64,
    id: i64,
) -> Result<Option<OAuthClientConfigRow>, canvas_db::Error> {
    rl_db::find_oauth_client_config(pool, account_id, id).await
}

async fn show_action(
    call: Call,
    account_id_raw: String,
    id_raw: String,
    lang: Option<String>,
) -> Outcome {
    let (account_id, _) = match authorize_json(&call, &account_id_raw, lang.as_deref()).await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };
    let Ok(id) = strip_json(&id_raw).parse::<i64>() else {
        return Ok(call.enc.render(
            StatusCode::NOT_FOUND,
            json!({ "error": "Rate limit setting not found" }),
        ));
    };
    let Some(row) = find_config(call.ctx.app.db.default_pool(), account_id, id).await? else {
        return Ok(call.enc.render(
            StatusCode::NOT_FOUND,
            json!({ "error": "Rate limit setting not found" }),
        ));
    };
    Ok(call.json(serialize_config(&row)))
}

fn param_str(obj: &indexmap::IndexMap<String, Param>, key: &str) -> Option<String> {
    obj.get(key).and_then(Param::text).map(str::to_string)
}

fn param_i32(obj: &indexmap::IndexMap<String, Param>, key: &str) -> Option<i32> {
    obj.get(key)
        .and_then(Param::text)
        .filter(|s| !s.trim().is_empty())
        .and_then(|s| s.trim().parse::<f64>().ok())
        .map(|f| f as i32)
}

fn validate_config(
    client_type: &str,
    identifier: &str,
    hwm: Option<i32>,
    max: Option<i32>,
    outflow: Option<i32>,
    upfront: Option<i32>,
    duplicate: bool,
) -> Vec<String> {
    let mut errors = Vec::new();
    if identifier.trim().is_empty() {
        errors.push("Identifier can't be blank".into());
    } else if duplicate {
        errors.push("Identifier has already been taken".into());
    }
    if client_type.trim().is_empty() {
        errors.push("Type can't be blank".into());
        errors.push("Type is not included in the list".into());
    } else if !CLIENT_TYPES.contains(&client_type) {
        errors.push("Type is not included in the list".into());
    }
    if !CUSTOM_THROTTLE_CLIENT_TYPES.contains(&client_type)
        && (max.is_some() || hwm.is_some() || outflow.is_some() || upfront.is_some())
    {
        errors.push(format!(
            "Type custom throttle parameters can only be set for client types: {}",
            CUSTOM_THROTTLE_CLIENT_TYPES.join(", ")
        ));
    }
    errors
}

async fn create_action(call: Call, account_id_raw: String, lang: Option<String>) -> Outcome {
    let (account_id, me) = match authorize_json(&call, &account_id_raw, lang.as_deref()).await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };
    let Some(Param::Hash(obj)) = call.params.value("rate_limit_setting") else {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "errors": [{ "message": "param is missing or the value is empty or invalid: rate_limit_setting" }] }),
        )));
    };
    let client_type = param_str(obj, "type").unwrap_or_default();
    let identifier = param_str(obj, "identifier").unwrap_or_default();
    let hwm = param_i32(obj, "throttle_high_water_mark");
    let max = if obj.contains_key("throttle_maximum") {
        param_i32(obj, "throttle_maximum")
    } else {
        hwm.map(|h| (h + 200).max(0))
    };
    let outflow = param_i32(obj, "throttle_outflow");
    let client_name = param_str(obj, "client_name");
    let comment = param_str(obj, "comment");

    let pool = call.ctx.app.db.default_pool();
    let dup = rl_db::oauth_client_config_exists(pool, account_id, &client_type, &identifier).await?;

    let errors = validate_config(&client_type, &identifier, hwm, max, outflow, None, dup);
    if !errors.is_empty() {
        return Ok(call.enc.render(StatusCode::UNPROCESSABLE_ENTITY, json!({ "errors": errors })));
    }

    let now = call.ctx.clock.now_naive();
    let id = rl_db::insert_oauth_client_config(
        pool,
        &client_type,
        &identifier,
        client_name.as_deref(),
        comment.as_deref(),
        account_id,
        max,
        hwm,
        outflow,
        me,
        now,
    )
    .await?;

    let row = find_config(pool, account_id, id)
        .await?
        .ok_or(crate::api::Fallback::AFTER_WRITE)?;
    Ok(call.enc.render(StatusCode::CREATED, serialize_config(&row)))
}

async fn update_action(
    call: Call,
    account_id_raw: String,
    id_raw: String,
    lang: Option<String>,
) -> Outcome {
    let (account_id, me) = match authorize_json(&call, &account_id_raw, lang.as_deref()).await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };
    let Ok(id) = strip_json(&id_raw).parse::<i64>() else {
        return Ok(call.enc.render(
            StatusCode::NOT_FOUND,
            json!({ "error": "Rate limit setting not found" }),
        ));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(existing) = find_config(pool, account_id, id).await? else {
        return Ok(call.enc.render(
            StatusCode::NOT_FOUND,
            json!({ "error": "Rate limit setting not found" }),
        ));
    };
    let Some(Param::Hash(obj)) = call.params.value("rate_limit_setting") else {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "errors": [{ "message": "param is missing or the value is empty or invalid: rate_limit_setting" }] }),
        )));
    };
    let hwm = if obj.contains_key("throttle_high_water_mark") {
        param_i32(obj, "throttle_high_water_mark")
    } else {
        existing.throttle_high_water_mark
    };
    let max = if obj.contains_key("throttle_maximum") {
        param_i32(obj, "throttle_maximum")
    } else if obj.contains_key("throttle_high_water_mark") {
        hwm.map(|h| (h + 200).max(0)).or(existing.throttle_maximum)
    } else {
        existing.throttle_maximum
    };
    let outflow = if obj.contains_key("throttle_outflow") {
        param_i32(obj, "throttle_outflow")
    } else {
        existing.throttle_outflow
    };
    let client_name = if obj.contains_key("client_name") {
        param_str(obj, "client_name")
    } else {
        existing.client_name
    };
    let comment = if obj.contains_key("comment") {
        param_str(obj, "comment")
    } else {
        existing.comment
    };

    let errors = validate_config(
        &existing.client_type,
        &existing.identifier,
        hwm,
        max,
        outflow,
        existing.throttle_upfront_cost,
        false,
    );
    if !errors.is_empty() {
        return Ok(call.enc.render(StatusCode::UNPROCESSABLE_ENTITY, json!({ "errors": errors })));
    }

    let now = call.ctx.clock.now_naive();
    rl_db::update_oauth_client_config(
        pool,
        id,
        account_id,
        max,
        hwm,
        outflow,
        client_name.as_deref(),
        comment.as_deref(),
        me,
        now,
    )
    .await?;

    let row = find_config(pool, account_id, id)
        .await?
        .ok_or(crate::api::Fallback::AFTER_WRITE)?;
    Ok(call.json(serialize_config(&row)))
}

async fn destroy_action(
    call: Call,
    account_id_raw: String,
    id_raw: String,
    lang: Option<String>,
) -> Outcome {
    let (account_id, _) = match authorize_json(&call, &account_id_raw, lang.as_deref()).await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };
    let Ok(id) = strip_json(&id_raw).parse::<i64>() else {
        return Ok(call.enc.render(
            StatusCode::NOT_FOUND,
            json!({ "error": "Rate limit setting not found" }),
        ));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(_) = find_config(pool, account_id, id).await? else {
        return Ok(call.enc.render(
            StatusCode::NOT_FOUND,
            json!({ "error": "Rate limit setting not found" }),
        ));
    };
    let now = call.ctx.clock.now_naive();
    rl_db::soft_delete_oauth_client_config(pool, id, account_id, now).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}
