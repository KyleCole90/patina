//! Remaining `AccountsController` routes (Batch 3):
//! - `GET    /acceptable_use_policy` (+ `.json`)
//! - `GET    /api/v1/course_creation_accounts` (+ `.json`)
//! - `GET    /api/v1/accounts/{account_id}/help_links` (+ `.json`)
//! - `GET    /api/v1/accounts/{account_id}/quiz_ip_filters` (+ `.json`)
//! - `GET    /api/v1/accounts/{account_id}/terms_of_service` (+ `.json`)
//! - `GET    /accounts` (+ `.json`)
//! - `GET    /accounts/{account_id}/courses/{id}` (`courses_redirect`)
//! - `GET    /accounts/{account_id}/search` & `/search/{tab}` (`course_user_search`)
//! - `GET    /accounts/{account_id}/eportfolio_moderation`
//! - `GET    /accounts/{account_id}/reports`
//! - `GET    /accounts/{account_id}/turnitin_confirmation`
//! - `GET    /accounts/{account_id}/statistics/over_time/{attribute}` (+ `.json`/`.csv`)
//! - `GET    /accounts/{account_id}/users/{id}/delete` (`confirm_delete_user`)
//! - `DELETE /api/v1/accounts/{account_id}/users` (`remove_users`)
//! - `PUT    /api/v1/accounts/{account_id}/users/bulk_update` (`update_users`)
//! - `PUT    /api/v1/accounts/{account_id}/users/{user_id}/restore` (`restore_user`)

use std::collections::HashSet;

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use canvas_core::id::GlobalId;
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::accounts_ext_rows as edb;
use canvas_db::accounts_rows as adb;
use canvas_flags::{Env as FlagEnv, EvalError, Target as FlagTarget};
use canvas_jobs::progress;
use canvas_jobs::queue::priority;
use canvas_jobs::ruby::{RubyOptions, RubyValue, Target, progress_process_job, shard_id_from_default};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, UserId};
use chrono::NaiveDate;
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page, Param};
use crate::page::{self, AccountShell, Crumb, Page as HtmlPage, Req, Shell};
use crate::redirect;
use crate::routes::accounts::accounts_api;
use crate::routes::accounts::{
    Outcome, Perm, accept_language, english, english_account, reject_student_view, require_user,
    resolve_account, ruby_array, status_json, strip_json, unauthorized,
};

fn wants_json(req: &Request) -> bool {
    if req.uri().path().ends_with(".json") {
        return true;
    }
    req.headers()
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|a| {
            let lower = a.to_ascii_lowercase();
            lower.contains("application/json") && !lower.contains("text/html")
        })
}

fn html_esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn titleize(s: &str) -> String {
    s.replace('_', " ")
        .split_whitespace()
        .map(|w| {
            let mut c = w.chars();
            match c.next() {
                None => String::new(),
                Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn parse_account_id(raw: &str, shell: &Shell) -> Result<i64, Fallback> {
    if raw == "self" {
        return Ok(shell.root.id);
    }
    let gid = GlobalId::parse(raw).ok_or(Fallback("non-numeric account_id"))?;
    if gid.shard() != 0 {
        return Err(Fallback("cross-shard account_id"));
    }
    Ok(gid.0)
}

async fn render_unauthorized_html(req: &Req, shell: &Shell) -> Result<Response, Fallback> {
    // Rails' page keeps the account as its context and lists its
    // top_navigation tools; this page renders without one.
    if shell.lists_top_navigation_tools() {
        return Err(Fallback("unauthorized account page with top_navigation tools"));
    }
    let content = "<div id=\"unauthorized_message\" class=\"ic-Error-page\">\n\
      <img class=\"ic-Error-img\" role=\"presentation\" alt=\"\" aria-hidden=\"true\" src=\"/images/401_permissions.svg\">\n\
      <h1>Access Denied</h1>\n\
      <p>You don't have access to view this resource.</p>\n\
    </div>";
    let mut res = page::render(
        req,
        shell,
        HtmlPage {
            title: Some("Unauthorized".into()),
            body_classes: vec!["full-width"],
            content: content.into(),
            ..HtmlPage::default()
        },
    )
    .await?;
    *res.status_mut() = StatusCode::UNAUTHORIZED;
    res.headers_mut()
        .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(res)
}

// ============================================================================
// `GET /acceptable_use_policy`
// ============================================================================

pub async fn acceptable_use_policy_web(State(app): State<AppState>, req: Request) -> Response {
    if wants_json(&req) {
        return accounts_api::acceptable_use_policy(State(app), req).await;
    }
    page::serve(app, req, acceptable_use_policy_html).await
}

async fn acceptable_use_policy_html(req: Req) -> Result<Response, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let root_id = req.ctx.domain_root_account.id;
    let mut tos = adb::find_terms_of_service(pool, root_id).await?;
    if tos.is_none() && root_id != 0 {
        let terms_req = canvas_db::settings::get(pool, "terms_required")
            .await?
            .unwrap_or_else(|| "true".into());
        let root = adb::find_account(pool, root_id).await?;
        let acct_terms_req = root
            .as_ref()
            .and_then(|r| r.settings.as_deref())
            .and_then(|s| yaml::decode(s).ok())
            .and_then(|v| v.get("terms_required").cloned())
            .map(|v| !matches!(v, Yaml::Bool(false) | Yaml::Nil))
            .unwrap_or(true);
        let passive = !(terms_req == "true" && acct_terms_req);
        adb::create_default_terms_of_service(pool, root_id, passive, req.ctx.clock.now_naive())
            .await?;
        tos = adb::find_terms_of_service(pool, root_id).await?;
    }
    if !req.ctx.app.test_mode
        && let Some(ref row) = tos
        && let Some(kind) = row.terms_type.strip_prefix("built_in:")
        && let Some(ext) =
            canvas_db::settings::get(pool, &format!("external_aup_url_for_{kind}")).await?
    {
        return Ok(redirect::found(&ext));
    }
    let shell = match req.ctx.login {
        Some(_) => Shell::load(&req).await?,
        None => Shell::load_anonymous(&req).await?,
    };
    let page = HtmlPage {
        bare: true,
        no_headers: true,
        content: String::new(),
        ..HtmlPage::default()
    };
    page::render(&req, &shell, page).await
}

// ============================================================================
// `GET /accounts` (`AccountsController#index`)
// ============================================================================

pub async fn accounts_index(State(app): State<AppState>, req: Request) -> Response {
    if wants_json(&req) {
        return accounts_api::index(State(app), req).await;
    }
    crate::routes::auth::login_redirect::serve_user(app, req, accounts_index_html).await
}

async fn accounts_index_html(req: Req) -> Result<Response, Fallback> {
    let shell = Shell::load(&req).await?;
    let page = HtmlPage {
        title: Some("Accounts".into()),
        crumbs: vec![Crumb::text("Accounts")],
        content: "<div id=\"context_list\"></div>".into(),
        ..HtmlPage::default()
    };
    page::render(&req, &shell, page).await
}

// ============================================================================
// `GET /api/v1/course_creation_accounts`
// ============================================================================

pub async fn course_creation_accounts(State(app): State<AppState>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| course_creation_accounts_action(call, lang)).await
}

async fn course_creation_accounts_action(call: Call, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = reject_student_view(&call).await? {
        return Ok(res);
    }
    let Some(me) = call.ctx.login.as_ref().map(|l| l.user.id) else {
        return Ok(call.json(Value::Array(vec![])));
    };
    let pool = call.ctx.app.db.default_pool();
    if adb::is_multi_shard(pool).await? {
        return Err(Fallback("multi-shard environment"));
    }

    let mut ids: Vec<i64> = Vec::new();
    let mut seen: HashSet<i64> = HashSet::new();
    let adminable = adb::user_adminable_account_ids(pool, me, false).await?;
    if !adminable.is_empty() {
        let scope = GroupScope {
            users: vec![UserId(me)],
            accounts: adminable.iter().copied().map(AccountId).collect(),
            ..Default::default()
        };
        let mut perm = Perm::load(&call, &scope).await?;
        let granted: Vec<i64> = perm
            .ask(|p| {
                adminable
                    .iter()
                    .copied()
                    .filter(|&aid| {
                        let a = p.account(AccountId(aid));
                        p.grants(a, Some(UserId(me)), "manage_courses_admin")
                            || p.grants(a, Some(UserId(me)), "manage_courses_add")
                    })
                    .collect()
            })
            .await?;
        for aid in granted {
            if seen.insert(aid) {
                ids.push(aid);
            }
            for sub in adb::all_sub_accounts_recursive_ids(pool, aid).await? {
                if seen.insert(sub) {
                    ids.push(sub);
                }
            }
        }
    }

    // Check enrollment-based course creation accounts (student/teacher enrollments)
    let enrolled_accounts =
        canvas_db::auth_admin_rows::enrolled_course_accounts_for_creation(pool, me).await?;
    if !enrolled_accounts.is_empty() {
        // Check if any enrolled root account allows student/teacher course creation
        let enr_acct_ids: Vec<i64> = enrolled_accounts.iter().map(|(a, _)| *a).collect();
        let root_settings =
            canvas_db::auth_admin_rows::root_settings_for_account_ids(pool, &enr_acct_ids).await?;
        let any_self_create = root_settings.iter().any(|raw| {
            let s = canvas_policy::facts::Settings::parse(raw.as_deref());
            s.truthy("teachers_can_create_courses")
                || s.truthy("students_can_create_courses")
                || s.truthy("enable_elementary_theming")
        });
        if any_self_create {
            return Err(Fallback("course_creation_accounts enrollment self-create"));
        }
        // Still check `manage_courses_admin` / `create_courses` on enrolled accounts
        let scope = GroupScope {
            users: vec![UserId(me)],
            accounts: enr_acct_ids.iter().copied().map(AccountId).collect(),
            ..Default::default()
        };
        let mut perm = Perm::load(&call, &scope).await?;
        let extra: Vec<i64> = perm
            .ask(|p| {
                enr_acct_ids
                    .iter()
                    .copied()
                    .filter(|&aid| {
                        let a = p.account(AccountId(aid));
                        p.grants(a, Some(UserId(me)), "manage_courses_admin")
                            || p.grants(a, Some(UserId(me)), "create_courses")
                    })
                    .collect()
            })
            .await?;
        for aid in extra {
            if seen.insert(aid) {
                ids.push(aid);
            }
        }
    }

    ids.sort_unstable();
    let Some(page) = Page::from_params(&call.params, ids.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let slice = page.slice(&ids);
    let link = page.link_header(
        &format!("{}/api/v1/course_creation_accounts", call.origin),
        &call.params,
    );
    let body = accounts_api::render_accounts_list(&call, slice, &[], false).await?;
    Ok(api::with_link(call.json(Value::Array(body)), &link))
}

// ============================================================================
// `GET /api/v1/accounts/{account_id}/help_links`
// ============================================================================

pub async fn help_links(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| help_links_action(call, account_id, lang)).await
}

async fn help_links_action(call: Call, raw_account: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    if let Some(res) = reject_student_view(&call).await? {
        return Ok(res);
    }
    let account = match resolve_account(&call, &raw_account).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    english_account(&call, account.id).await?;
    if account.id != call.ctx.domain_root_account.id {
        return Ok(call.json(json!({})));
    }
    let pool = call.ctx.app.db.default_pool();
    let site_admin_id = canvas_db::accounts::special(pool, "site_admin")
        .await?
        .map(|a| a.id);
    let flag_env = FlagEnv {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id,
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: call.ctx.app.test_mode,
    };
    let acct_target = FlagTarget::account(&flag_env, account.id)
        .await
        .map_err(|_| Fallback("help_links flag target"))?;
    let ada = flag_env
        .feature_enabled(&acct_target, "ada_chatbot")
        .await
        .map_err(|e| match e {
            EvalError::Unported(w) => Fallback(w),
            EvalError::Db(_) => Fallback("database error"),
        })?;
    let show_feedback = canvas_db::settings::get(pool, "show_feedback_link")
        .await?
        .as_deref()
        == Some("true");

    let parsed = account
        .settings
        .as_deref()
        .and_then(|s| yaml::decode(s).ok());
    let str_setting = |k: &str| -> Option<String> {
        match parsed.as_ref()?.get(k)? {
            Yaml::Str(s) if !s.is_empty() => Some(s.clone()),
            _ => None,
        }
    };
    let help_link_name = str_setting("help_link_name").unwrap_or_else(|| "Help".into());
    let help_link_icon = str_setting("help_link_icon").unwrap_or_else(|| "help".into());
    let custom_links =
        crate::routes::chrome::account_help_links(account.settings.as_deref(), ada, show_feedback)?;
    let default_links = crate::routes::chrome::default_help_links(ada, show_feedback);
    Ok(call.json(json!({
        "help_link_name": help_link_name,
        "help_link_icon": help_link_icon,
        "custom_help_links": custom_links.into_iter().map(Value::Object).collect::<Vec<_>>(),
        "default_help_links": default_links.into_iter().map(Value::Object).collect::<Vec<_>>(),
    })))
}

// ============================================================================
// `GET /api/v1/accounts/{account_id}/quiz_ip_filters`
// ============================================================================

pub async fn quiz_ip_filters(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| quiz_ip_filters_action(call, account_id, lang)).await
}

async fn quiz_ip_filters_action(call: Call, raw_account: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    if let Some(res) = reject_student_view(&call).await? {
        return Ok(res);
    }
    let account = match resolve_account(&call, &raw_account).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    english_account(&call, account.id).await?;
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(account.id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| p.grants(p.account(AccountId(account.id)), Some(UserId(me)), "read"))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let pool = call.ctx.app.db.default_pool();
    let start_account_id = if let Some(uuid) = call.params.get("course_uuid").filter(|s| !s.is_empty()) {
        let cid = canvas_db::auth_admin_rows::course_account_id_by_uuid(pool, uuid).await?;
        cid.unwrap_or(account.id)
    } else {
        account.id
    };

    let chain = adb::account_chain(pool, start_account_id).await?;
    let search_term = call
        .params
        .get("search_term")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase);

fn yaml_to_json(v: &Yaml) -> Value {
    match v {
        Yaml::Nil => Value::Null,
        Yaml::Bool(b) => Value::Bool(*b),
        Yaml::Int(i) => Value::Number((*i).into()),
        Yaml::Float(f) => serde_json::Number::from_f64(*f).map_or(Value::Null, Value::Number),
        Yaml::Str(s) | Yaml::Symbol(s) => Value::String(s.clone()),
        Yaml::Array(arr) => Value::Array(arr.iter().map(yaml_to_json).collect()),
        Yaml::Hash(entries) | Yaml::HashWithIndifferentAccess(entries) => {
            let mut m = Map::new();
            for (k, val) in entries {
                let ks = match k {
                    Yaml::Str(s) | Yaml::Symbol(s) => s.clone(),
                    _ => continue,
                };
                m.insert(ks, yaml_to_json(val));
            }
            Value::Object(m)
        }
        _ => Value::Null,
    }
}

    let mut filters: Vec<(String, String, Value)> = Vec::new();
    for acct in &chain {
        let Some(raw) = acct.settings.as_deref() else {
            continue;
        };
        let Ok(doc) = yaml::decode(raw) else {
            continue;
        };
        let Some(ip_map) = doc.get("ip_filters") else {
            continue;
        };
        let entries = match ip_map {
            Yaml::Hash(e) | Yaml::HashWithIndifferentAccess(e) => e,
            _ => continue,
        };
        for (k, v) in entries {
            let key = match k {
                Yaml::Str(s) | Yaml::Symbol(s) => s.clone(),
                _ => continue,
            };
            if let Some(ref needle) = search_term
                && !key.to_lowercase().contains(needle.as_str())
            {
                continue;
            }
            filters.push((key, acct.name.clone().unwrap_or_default(), yaml_to_json(v)));
        }
    }
    filters.sort_by(|a, b| a.0.cmp(&b.0));

    let Some(page) = Page::from_params(&call.params, filters.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let slice = page.slice(&filters);
    let link = page.link_header(
        &format!("{}/api/v1/accounts/{}/quiz_ip_filters", call.origin, account.id),
        &call.params,
    );
    let out: Vec<Value> = slice
        .iter()
        .map(|(name, acct_name, filter)| {
            json!({
                "name": name,
                "account": acct_name,
                "filter": filter,
            })
        })
        .collect();
    Ok(api::with_link(
        call.json(json!({ "quiz_ip_filters": out })),
        &link,
    ))
}

// ============================================================================
// `GET /api/v1/accounts/{account_id}/terms_of_service`
// ============================================================================

pub async fn terms_of_service(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| terms_of_service_action(call, account_id, lang)).await
}

async fn terms_of_service_action(call: Call, raw_account: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = reject_student_view(&call).await? {
        return Ok(res);
    }
    let account = match resolve_account(&call, &raw_account).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let root_id = account.resolved_root_account_id();
    let Some(tos) = adb::find_terms_of_service(pool, root_id).await? else {
        return Err(Fallback("terms_of_service missing row"));
    };
    let Some(tos_full) = adb::find_terms_of_service_full(pool, root_id).await? else {
        return Err(Fallback("terms_of_service missing full row"));
    };

    // `account.self_registration_type` = `canvas_authentication_provider.try(:self_registration)`
    let canvas_ap = canvas_db::auth_admin_rows::canvas_auth_self_registration(pool, account.id).await?;
    let self_reg: Value = match canvas_ap {
        None => Value::Null,
        Some((Some(true), filter)) => filter.map_or(Value::Null, Value::String),
        Some(_) => Value::String("none".into()),
    };

    Ok(call.json(json!({
        "id": tos.id,
        "terms_type": tos.terms_type,
        "passive": tos_full.passive,
        "account_id": tos_full.account_id,
        "content": tos.content,
        "self_registration_type": self_reg,
    })))
}

// ============================================================================
// `GET /accounts/{account_id}/courses/{id}` (`courses_redirect`)
// ============================================================================

pub async fn courses_redirect(
    State(app): State<AppState>,
    Path((_account_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| async move {
        Ok(redirect::found(&format!("{}/courses/{id}", call.origin)))
    })
    .await
}

// ============================================================================
// `GET /accounts/{account_id}/search/{tab}` (`course_user_search`)
// ============================================================================

pub async fn search_tab(
    State(app): State<AppState>,
    Path((account_id, tab)): Path<(String, String)>,
    req: Request,
) -> Response {
    if tab == "users" {
        crate::routes::accounts::pages::users(State(app), Path(account_id), req).await
    } else {
        crate::routes::accounts::pages::show(State(app), Path(account_id), req).await
    }
}

// ============================================================================
// `GET /accounts/{account_id}/reports`
// ============================================================================

pub async fn reports(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    crate::routes::auth::login_redirect::serve_user(app, req, move |req| {
        reports_page(req, account_id)
    })
    .await
}

async fn reports_page(req: Req, account_raw: String) -> Result<Response, Fallback> {
    let shell = Shell::load(&req).await?;
    let account_id = parse_account_id(&account_raw, &shell)?;
    let pool = req.ctx.app.db.default_pool();
    let Some(acct) = adb::find_account(pool, account_id).await? else {
        return Err(Fallback("accounts#reports missing account"));
    };
    let root_id = acct.resolved_root_account_id();
    let flag_env = FlagEnv {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let root_target = FlagTarget::account(&flag_env, root_id)
        .await
        .map_err(|_| Fallback("accounts#reports flag target"))?;
    let new_ui = flag_env
        .feature_enabled(&root_target, "new_account_reports_ui")
        .await
        .map_err(|e| match e {
            EvalError::Unported(w) => Fallback(w),
            EvalError::Db(_) => Fallback("database error"),
        })?;
    if !new_ui {
        let mut res = page::render(
            &req,
            &shell,
            HtmlPage {
                title: Some("Page Not Found".into()),
                js_bundles: vec!["not_found_index"],
                css_bundles: vec!["not_found_index"],
                content: "<div>\n  <div id=\"not_found_root\"></div>\n\n<div class=\"ic-Error-page\">\n  <h1>Page Not Found</h1>\n</div>\n</div>\n".into(),
                ..HtmlPage::default()
            },
        )
        .await?;
        *res.status_mut() = StatusCode::NOT_FOUND;
        return Ok(res);
    }

    let ctx = AccountShell::load(&req, &shell, account_id, &["read_reports"]).await?;
    if !ctx.can("read_reports") {
        return render_unauthorized_html(&req, &shell).await;
    }
    let acct_name = acct.name.unwrap_or_default();
    let page = ctx.page(HtmlPage {
        title: Some(format!("Reports: {acct_name}")),
        active_tab: Some("account_reports"),
        crumbs: vec![Crumb::text("Reports")],
        css_bundles: vec!["reports"],
        instui_topnav: true,
        content: "<div id=\"reports_mount_point\"></div>".into(),
        ..HtmlPage::default()
    });
    page::render(&req, &shell, page).await
}

// ============================================================================
// `GET /accounts/{account_id}/eportfolio_moderation`
// ============================================================================

pub async fn eportfolio_moderation(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    crate::routes::auth::login_redirect::serve_user(app, req, move |req| {
        eportfolio_moderation_page(req, account_id)
    })
    .await
}

async fn eportfolio_moderation_page(req: Req, account_raw: String) -> Result<Response, Fallback> {
    let shell = Shell::load(&req).await?;
    let account_id = parse_account_id(&account_raw, &shell)?;
    let ctx = AccountShell::load(&req, &shell, account_id, &["moderate_user_content"]).await?;
    if !ctx.can("moderate_user_content") {
        return render_unauthorized_html(&req, &shell).await;
    }
    let pool = req.ctx.app.db.default_pool();
    let page_num: i64 = req
        .params
        .get("page")
        .and_then(|s| s.parse::<i64>().ok())
        .filter(|&n| n >= 1)
        .unwrap_or(1);
    let per_page: i64 = 100;
    let offset = (page_num - 1) * per_page;
    let rows =
        canvas_db::auth_admin_rows::list_moderation_eportfolios(pool, account_id, per_page, offset)
            .await?;

    let mut grouped: Vec<(i64, Vec<canvas_db::auth_admin_rows::ModEpRow>)> = Vec::new();
    for r in rows {
        if let Some((_, list)) = grouped.iter_mut().find(|(uid, _)| *uid == r.user_id) {
            list.push(r);
        } else {
            grouped.push((r.user_id, vec![r]));
        }
    }

    let trunc30 = |s: &str| -> String {
        let chars: Vec<char> = s.chars().collect();
        if chars.len() <= 30 {
            s.to_string()
        } else {
            let mut out: String = chars[..27].iter().collect();
            out.push_str("...");
            out
        }
    };

    let mut tbody = String::new();
    for (uid, list) in &grouped {
        let rowspan = list.len();
        for (idx, ep) in list.iter().enumerate() {
            tbody.push_str("          <tr>\n");
            if idx == 0 {
                let uname = html_esc(&trunc30(ep.user_short_name.as_deref().unwrap_or("")));
                tbody.push_str(&format!(
                    "              <td rowspan=\"{rowspan}\">\n                <a href=\"/users/{uid}\">{uname}</a>\n              </td>\n"
                ));
            }
            let status_raw = ep.spam_status.as_deref().unwrap_or("");
            let display_status = match status_raw {
                "flagged_as_possible_spam" => "Needs review: flagged as possible spam",
                "marked_as_spam" => "Marked as spam",
                "marked_as_safe" => "Marked as safe",
                _ => "Not reviewed",
            };
            let ep_name = html_esc(&trunc30(
                ep.name.as_deref().filter(|s| !s.is_empty()).unwrap_or("Untitled"),
            ));
            let is_public = ep.public == Some(true);
            let path = if is_public {
                format!("/eportfolios/{}", ep.id)
            } else {
                format!(
                    "/eportfolios/{}?verifier={}",
                    ep.id,
                    ep.uuid.as_deref().unwrap_or("")
                )
            };
            let visibility = match status_raw {
                "flagged_as_possible_spam" => {
                    "Administrators and author only (flagged as possible spam)"
                }
                "marked_as_spam" => "Administrators and author only (marked as spam)",
                _ if is_public => "Everyone (public)",
                _ => "Anyone with a direct link (private)",
            };
            tbody.push_str(&format!(
                "            <td>\n              <a href=\"{path}\">{ep_name}</a>\n              <br />\n              <span class=\"{status_raw}\">{display_status}</span>\n            </td>\n            <td>{visibility}</td>\n          </tr>\n"
            ));
        }
    }

    let content = format!(
        r#"<div>
  <h1>Eportfolio Moderation</h1>

  <p>
    Deleting a user will destroy all of their ePortfolios. Alternatively, ePortfolios can be individually marked as 'spam' or 'safe' to modify their visibility.
  </p>
  <p>
    Explanation of statuses:
    <ul>
      <li>'Needs review: flagged as possible spam': Instructure's systems have identified this ePortfolio as possible spam, and it needs administrator review. It is only visible to the original author and administrators.</li>
      <li>'Marked as spam': An administrator has reviewed this ePortfolio and marked it as spam. It is only visible to the original author and administrators.</li>
      <li>'Marked as safe': An administrator has reviewed this ePortfolio and marked it as safe. It is visible to its original intended audience.</li>
    </ul>
  </p>

  

  <table>
    <thead>
      <tr>
        <th>Author</th>
        <th>Eportfolio</th>
        <th>Currently Visible To</th>
      </tr>
    </thead>

    <tbody>
{tbody}    </tbody>
  </table>
</div>
"#
    );

    let page = ctx.page(HtmlPage {
        title: Some("Eportfolio Moderation".into()),
        active_tab: Some("eportfolio_moderation"),
        crumbs: vec![Crumb::text("Eportfolio Moderation")],
        js_bundles: vec!["eportfolio_moderation"],
        css_bundles: vec!["eportfolio_moderation"],
        instui_topnav: true,
        content,
        ..HtmlPage::default()
    });
    page::render(&req, &shell, page).await
}

// ============================================================================
// `GET /accounts/{account_id}/turnitin_confirmation`
// ============================================================================

pub async fn turnitin_confirmation(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        turnitin_confirmation_action(call, account_id, lang)
    })
    .await
}

async fn turnitin_confirmation_action(
    call: Call,
    raw_account: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let account = match resolve_account(&call, &raw_account).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(account.id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| {
            p.grants(
                p.account(AccountId(account.id)),
                Some(UserId(me)),
                "manage_account_settings",
            )
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let host_raw = call.params.get("turnitin_host").unwrap_or("").trim();
    if host_raw.is_empty()
        || !matches!(
            host_raw.to_ascii_lowercase().as_str(),
            "api.turnitin.com"
                | "api.turnitinuk.com"
                | "sandbox.turnitin.com"
                | "www.turnitin.com"
                | "www.turnitinuk.com"
        )
    {
        return Ok(call.json(json!({ "success": false })));
    }
    // Live Turnitin API calls stay on Rails
    Err(Fallback("turnitin_confirmation live request"))
}

// ============================================================================
// `GET /accounts/{account_id}/statistics/over_time/{attribute}` (+ `.json`/`.csv`)
// ============================================================================

pub async fn statistics_graph(
    State(app): State<AppState>,
    Path((account_id, raw_attr)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let accept_csv = req
        .headers()
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|a| a.to_ascii_lowercase().contains("text/csv"));
    api::serve(app, req, move |call| {
        statistics_graph_action(call, account_id, raw_attr, accept_csv, lang)
    })
    .await
}

fn report_value_over_time(data: &Value, key: &str, now_ts: i64) -> Vec<(i64, Value)> {
    let mut items: Vec<(i64, Value)> = Vec::new();
    if let Some(months) = data.get("monthly").and_then(Value::as_array) {
        for m in months {
            let Some(val) = m.get(key) else { continue };
            if val.is_null() {
                continue;
            }
            let Some(year) = m.get("year").and_then(Value::as_i64) else { continue };
            let Some(month) = m.get("month").and_then(Value::as_u64) else { continue };
            let (ny, nm) = if month >= 12 {
                (year as i32 + 1, 1u32)
            } else {
                (year as i32, month as u32 + 1)
            };
            let Some(next_first) = NaiveDate::from_ymd_opt(ny, nm, 1) else { continue };
            let Some(last_day) = next_first.pred_opt() else { continue };
            let Some(dt) = last_day.and_hms_opt(0, 0, 0) else { continue };
            let stamp = dt.and_utc().timestamp();
            if stamp > now_ts {
                continue;
            }
            items.push((stamp * 1000, val.clone()));
        }
    }
    if let Some(weeks) = data.get("weekly").and_then(Value::as_array) {
        for w in weeks {
            let Some(val) = w.get(key) else { continue };
            if val.is_null() {
                continue;
            }
            let Some(year) = w.get("year").and_then(Value::as_i64) else { continue };
            let Some(week) = w.get("week").and_then(Value::as_i64) else { continue };
            let stamp = (week * 604_800) + ((year - 1970) * 31_556_926);
            if stamp > now_ts {
                continue;
            }
            items.push((stamp * 1000, val.clone()));
        }
    }
    items.sort_by_key(|(ts, _)| *ts);
    let mut seen = HashSet::new();
    items.retain(|(ts, _)| seen.insert(*ts));
    items
}

async fn statistics_graph_action(
    call: Call,
    raw_account: String,
    raw_attr: String,
    accept_csv: bool,
    lang: Option<String>,
) -> Outcome {
    let (attr, is_csv) = if let Some(a) = raw_attr.strip_suffix(".csv") {
        (a, true)
    } else if let Some(a) = raw_attr.strip_suffix(".json") {
        (a, false)
    } else {
        (raw_attr.as_str(), accept_csv)
    };
    let plain_401 = |msg: &'static str| {
        let mut res = (StatusCode::UNAUTHORIZED, msg).into_response();
        res.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/plain; charset=utf-8"),
        );
        res
    };
    english(&call, lang.as_deref()).await?;
    let me = if is_csv {
        match call
            .ctx
            .login
            .as_ref()
            .filter(|l| matches!(l.source, crate::auth::Source::Session))
        {
            Some(l) => l.user.id,
            None => return Ok(plain_401("Unauthenticated")),
        }
    } else {
        if let Some(res) = require_user(&call)? {
            return Ok(res);
        }
        call.ctx.login.as_ref().unwrap().user.id
    };
    let account = match resolve_account(&call, &raw_account).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(account.id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| p.grants(p.account(AccountId(account.id)), Some(UserId(me)), "view_statistics"))
        .await?;
    if !allowed {
        return Ok(if is_csv {
            plain_401("Unauthorized")
        } else {
            unauthorized(&call)
        });
    }

    let pool = call.ctx.app.db.default_pool();
    let raw_data =
        canvas_db::auth_admin_rows::latest_progressive_report_snapshot(pool, account.id).await?;

    let items: Option<Vec<(i64, Value)>> = match raw_data {
        None => None,
        Some(data_opt) => {
            let v: Value = serde_json::from_str(data_opt.as_deref().unwrap_or("{}"))
                .unwrap_or(Value::Object(Map::new()));
            Some(report_value_over_time(&v, attr, call.ctx.clock.now().timestamp()))
        }
    };

    if is_csv {
        let Some(rows) = items else {
            return Err(Fallback("statistics_graph csv with nil snapshot"));
        };
        let mut out = String::from("Timestamp,Value\n");
        for (ts, val) in rows {
            let v_str = match val {
                Value::String(s) => s,
                other => other.to_string(),
            };
            out.push_str(&format!("{},{}\n", ts / 1000, v_str));
        }
        let acct_name = account.name.unwrap_or_default();
        let filename = format!("{} Report for {acct_name}.csv", titleize(attr));
        let mut res = (StatusCode::OK, out).into_response();
        res.headers_mut()
            .insert(header::CONTENT_TYPE, HeaderValue::from_static("text/csv"));
        let escaped_fn = filename.replace('"', "\\\"");
        let mut encoded_fn = String::new();
        for b in filename.as_bytes() {
            match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                    encoded_fn.push(*b as char);
                }
                _ => encoded_fn.push_str(&format!("%{b:02X}")),
            }
        }
        if let Ok(v) = HeaderValue::from_str(&format!(
            "attachment; filename=\"{escaped_fn}\"; filename*=UTF-8''{encoded_fn}"
        )) {
            res.headers_mut().insert(header::CONTENT_DISPOSITION, v);
        }
        Ok(res)
    } else {
        let json_val = match items {
            None => Value::Null,
            Some(rows) => Value::Array(
                rows.into_iter()
                    .map(|(ts, val)| json!([ts, val]))
                    .collect(),
            ),
        };
        Ok(call.json(json_val))
    }
}

// ============================================================================
// `GET /accounts/{account_id}/users/{id}/delete` (`confirm_delete_user`)
// ============================================================================

pub async fn confirm_delete_user(
    State(app): State<AppState>,
    Path((account_id, user_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    crate::routes::auth::login_redirect::serve_user(app, req, move |req| {
        confirm_delete_user_page(req, account_id, user_id)
    })
    .await
}

async fn confirm_delete_user_page(
    req: Req,
    account_raw: String,
    user_raw: String,
) -> Result<Response, Fallback> {
    let shell = Shell::load(&req).await?;
    let account_id = parse_account_id(&account_raw, &shell)?;
    let pool = req.ctx.app.db.default_pool();
    let Some(acct) = adb::find_account(pool, account_id).await? else {
        return Err(Fallback("confirm_delete_user missing account"));
    };
    if !acct.is_root() {
        let mut res = page::render(
            &req,
            &shell,
            HtmlPage {
                title: Some("Page Not Found".into()),
                js_bundles: vec!["not_found_index"],
                css_bundles: vec!["not_found_index"],
                content: "<div>\n  <div id=\"not_found_root\"></div>\n\n<div class=\"ic-Error-page\">\n  <h1>Page Not Found</h1>\n</div>\n</div>\n".into(),
                ..HtmlPage::default()
            },
        )
        .await?;
        *res.status_mut() = StatusCode::NOT_FOUND;
        return Ok(res);
    }

    let me = shell.user.id;
    let target_uid = crate::api::find::user_id(pool, req.ctx.domain_root_account.id, Some(me), &user_raw)
        .await?
        .ok_or(Fallback("confirm_delete_user user not found"))?;
    let Some(user) = canvas_db::users::profile(pool, target_uid).await? else {
        return Err(Fallback("confirm_delete_user user not found"));
    };
    if !edb::user_associated_with_account(pool, account_id, target_uid).await? {
        return Ok(redirect::found(&format!("{}/accounts/{account_id}", req.base_url())));
    }

    let pseudonyms = edb::active_pseudonyms_for_user(pool, target_uid).await?;
    if pseudonyms.iter().any(|p| p.account_id != account_id) {
        return Err(Fallback("confirm_delete_user multi-account pseudonyms"));
    }
    let Some(check) = pseudonyms.first() else {
        return Err(Fallback("confirm_delete_user no pseudonym"));
    };
    let scope = GroupScope {
        users: vec![UserId(me), UserId(target_uid)],
        accounts: vec![
            AccountId(account_id),
            AccountId(shell.site_admin),
            AccountId(shell.root.id),
        ],
        ..Default::default()
    };
    let facts = canvas_policy::enrollment_facts::load_groups(pool, &scope).await?;
    let mut flags = crate::policy_flags::PolicyFlags::new(&req.ctx.app.flags);
    let flag_env = FlagEnv {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let now = req.ctx.clock.now_naive();
    let (update, manage_sis) = flags
        .settle(&flag_env, |features| {
            let p = canvas_policy::Policy::new(&facts, features, now);
            let a = p.account(AccountId(account_id));
            let logins = p.grants(a, Some(UserId(me)), "manage_user_logins");
            let subset =
                p.has_subset_of_account_permissions(UserId(target_uid), Some(UserId(me)), AccountId(account_id));
            let read = p
                .facts
                .users
                .get(&UserId(target_uid))
                .is_some_and(|u| p.grants(u, Some(UserId(me)), "read"));
            let upd = logins && subset && read;
            (upd, upd && p.grants(a, Some(UserId(me)), "manage_sis"))
        })
        .await?;
    let delete = if check.sis_user_id.is_some() { manage_sis } else { update };
    let allowed = delete && (manage_sis || !edb::has_active_sis_pseudonym(pool, account_id, me).await?);
    if !allowed {
        return render_unauthorized_html(&req, &shell).await;
    }

    let ctx = AccountShell::load(&req, &shell, account_id, &[]).await?;
    let acct_name = html_esc(acct.name.as_deref().unwrap_or(""));
    let user_name = html_esc(user.name.as_deref().unwrap_or(""));
    let mut csrf_pad = [0u8; canvas_core::csrf::TOKEN_LEN];
    let _ = getrandom::fill(&mut csrf_pad);
    let csrf = html_esc(&canvas_core::csrf::mask(&req.ctx.csrf.token, csrf_pad));
    let action_url = format!("{}/accounts/{account_id}/users/{target_uid}", req.base_url());
    let cancel_url = format!("{}/accounts/{account_id}", req.base_url());
    let content = format!(
        "<h2>Confirm Delete {user_name} from {acct_name}</h2>\n\n\
         <form action=\"{action_url}\" accept-charset=\"UTF-8\" method=\"post\">\
         <input type=\"hidden\" name=\"_method\" value=\"delete\" autocomplete=\"off\" />\
         <input type=\"hidden\" name=\"authenticity_token\" value=\"{csrf}\" autocomplete=\"off\" />\n\
           Are you sure you want to delete this user from the account {acct_name}?\n\
           This will remove the user's data (including grades) from all\n\
           courses and groups.  This process cannot be undone.\n\n\
           <div class=\"form-actions\">\n\
             <a href=\"{cancel_url}\" class=\"btn\">Cancel</a>\n\
             <button type=\"submit\" class=\"btn btn-primary\">Delete {user_name}</button>\n\
           </div>\n\
         </form>"
    );
    let page = ctx.page(HtmlPage {
        title: Some("Confirm Delete".into()),
        crumbs: vec![Crumb::text("Confirm Delete")],
        content,
        ..HtmlPage::default()
    });
    page::render(&req, &shell, page).await
}

// ============================================================================
// `DELETE /api/v1/accounts/{account_id}/users` (`remove_users`)
// `PUT    /api/v1/accounts/{account_id}/users/bulk_update` (`update_users`)
// ============================================================================

pub async fn remove_users(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| remove_users_action(call, account_id, lang)).await
}

pub async fn update_users(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| update_users_action(call, account_id, lang)).await
}

async fn remove_users_action(call: Call, raw_account: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let account = match resolve_account(&call, &raw_account).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(account.id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| {
            p.grants(
                p.account(AccountId(account.id)),
                Some(UserId(me)),
                "manage_users_in_bulk",
            )
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let user_ids = ruby_array(&call.params, "user_ids").unwrap_or_default();
    if user_ids.len() > 100 {
        return Ok(status_json(
            &call,
            StatusCode::BAD_REQUEST,
            json!({ "errors": "Too many users to update at once." }),
        ));
    }

    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let shard_id = shard_id_from_default(canvas_db::default_shard_id(pool).await?);
    let mut tx = pool.begin().await?;
    let prog = progress::create(
        &mut tx,
        "remove_users_from_account",
        "Account",
        account.id,
        Some(me),
        now,
    )
    .await?;
    let target = Target::Object {
        class: "Account::BulkUpdate".into(),
        ivars: vec![
            (
                RubyValue::Str("context".into()),
                RubyValue::ActiveRecord {
                    class: "Account".into(),
                    id: account.id,
                },
            ),
            (
                RubyValue::Str("current_user".into()),
                RubyValue::ActiveRecord {
                    class: "User".into(),
                    id: me,
                },
            ),
        ],
    };
    let kwargs = vec![(
        "user_ids".into(),
        RubyValue::Array(user_ids.into_iter().map(RubyValue::Str).collect()),
    )];
    let opts = RubyOptions {
        priority: priority::NORMAL,
        run_at: Some(now),
        shard_id,
        ..RubyOptions::default()
    };
    progress_process_job(&mut tx, &prog, target, "remove_users", vec![], kwargs, opts, false, now)
        .await
        .map_err(|_| Fallback("remove_users enqueue"))?;
    tx.commit().await?;
    Ok(call.json(prog.json(None, &call.origin)))
}

async fn update_users_action(call: Call, raw_account: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let account = match resolve_account(&call, &raw_account).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(account.id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| {
            p.grants(
                p.account(AccountId(account.id)),
                Some(UserId(me)),
                "manage_users_in_bulk",
            )
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let user_ids = ruby_array(&call.params, "user_ids").unwrap_or_default();
    if user_ids.len() > 100 {
        return Ok(status_json(
            &call,
            StatusCode::BAD_REQUEST,
            json!({ "errors": "Too many users to update at once." }),
        ));
    }

    let mut user_params_entries = Vec::new();
    if let Some(Param::Hash(um)) = call.params.value("user")
        && let Some(ev) = um.get("event").and_then(Param::text)
    {
        user_params_entries.push((RubyValue::Str("event".into()), RubyValue::Str(ev.to_string())));
    }

    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let shard_id = shard_id_from_default(canvas_db::default_shard_id(pool).await?);
    let mut tx = pool.begin().await?;
    let prog = progress::create(
        &mut tx,
        "update_multiple_users",
        "Account",
        account.id,
        Some(me),
        now,
    )
    .await?;
    let target = Target::Object {
        class: "Account::BulkUpdate".into(),
        ivars: vec![
            (
                RubyValue::Str("context".into()),
                RubyValue::ActiveRecord {
                    class: "Account".into(),
                    id: account.id,
                },
            ),
            (
                RubyValue::Str("current_user".into()),
                RubyValue::ActiveRecord {
                    class: "User".into(),
                    id: me,
                },
            ),
        ],
    };
    let kwargs = vec![
        (
            "user_ids".into(),
            RubyValue::Array(user_ids.into_iter().map(RubyValue::Str).collect()),
        ),
        (
            "user_params".into(),
            RubyValue::HashWithIndifferentAccess(user_params_entries),
        ),
    ];
    let opts = RubyOptions {
        priority: priority::NORMAL,
        run_at: Some(now),
        shard_id,
        ..RubyOptions::default()
    };
    progress_process_job(&mut tx, &prog, target, "update_users", vec![], kwargs, opts, false, now)
        .await
        .map_err(|_| Fallback("update_users enqueue"))?;
    tx.commit().await?;
    Ok(call.json(prog.json(None, &call.origin)))
}

// ============================================================================
// `PUT /api/v1/accounts/{account_id}/users/{user_id}/restore` (`restore_user`)
// ============================================================================

pub async fn restore_user(
    State(app): State<AppState>,
    Path((account_id, user_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        restore_user_action(call, account_id, user_id, lang)
    })
    .await
}

async fn restore_user_action(
    call: Call,
    raw_account: String,
    raw_user: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let account = match resolve_account(&call, &raw_account).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    if !account.is_root() {
        return Ok(call.error(ApiError::NotFound));
    }
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let Some(target_uid) =
        crate::api::find::user_id(pool, call.ctx.domain_root_account.id, Some(me), strip_json(&raw_user)).await?
    else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some((user_state, frd_deleted)) =
        canvas_db::auth_admin_rows::user_restore_state(pool, target_uid).await?
    else {
        return Ok(call.error(ApiError::NotFound));
    };
    let _ = frd_deleted;

    // Most recently deleted pseudonym in `@account` (`pseudonym_for_restoration_in`)
    let pseudonym_id =
        canvas_db::auth_admin_rows::pseudonym_for_restoration(pool, target_uid, account.id).await?;
    let Some((pid, _pstate)) = pseudonym_id else {
        return Ok(call.error(ApiError::NotFound));
    };

    let scope = GroupScope {
        users: vec![UserId(me), UserId(target_uid)],
        accounts: vec![AccountId(account.id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let is_permissible = perm
        .ask(|p| {
            let a = p.account(AccountId(account.id));
            p.grants(a, Some(UserId(me)), "manage_user_logins")
                && p.has_subset_of_account_permissions(UserId(target_uid), Some(UserId(me)), AccountId(account.id))
        })
        .await?;
    if !is_permissible {
        return Ok(unauthorized(&call));
    }

    let has_active_pseudonym =
        canvas_db::auth_admin_rows::has_active_pseudonym_in_account(pool, account.id, target_uid)
            .await?;
    if has_active_pseudonym && user_state != "deleted" {
        return Ok(status_json(
            &call,
            StatusCode::BAD_REQUEST,
            json!({ "errors": "User not deleted" }),
        ));
    }

    let now = call.ctx.clock.now_naive();
    canvas_db::auth_admin_rows::restore_user_and_pseudonym(
        pool,
        target_uid,
        pid,
        account.id,
        user_state == "deleted",
        now,
    )
    .await?;

    let val = crate::routes::users::profile_api::user_json_value_by_id(
        &call,
        me,
        target_uid,
        account.id,
        &[],
    )
    .await?
    .ok_or(Fallback("restore_user missing user json"))?;
    Ok(call.json(val))
}
