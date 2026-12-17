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
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::accounts_ext_rows as edb;
use canvas_db::accounts_rows as adb;
use canvas_flags::{Env as FlagEnv, Target as FlagTarget};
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
    crate::api::format::negotiated_accept(req.headers()).is_some_and(|a| {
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

async fn render_unauthorized_html(req: &Req, shell: &Shell, ctx: AccountShell) -> Result<Response, Fallback> {
    super::pages::render_unauthorized_html(req, shell, ctx).await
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

async fn root_terms(ctx: &crate::ctx::Ctx, root_id: i64) -> Result<Option<adb::TosRow>, Fallback> {
    let pool = ctx.app.db.default_pool();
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
        // write-safety: ON CONFLICT DO NOTHING; Rails' rerun finds it
        adb::create_default_terms_of_service(pool, root_id, passive, ctx.clock.now_naive())
            .await?;
        tos = adb::find_terms_of_service(pool, root_id).await?;
    }
    Ok(tos)
}

async fn acceptable_use_policy_html(req: Req) -> Result<Response, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let root_id = req.ctx.domain_root_account.id;
    let tos = root_terms(&req.ctx, root_id).await?;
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
        // `accounts.pluck(:id)` first, then every sub-account list
        for &aid in &granted {
            if seen.insert(aid) {
                ids.push(aid);
            }
        }
        for aid in granted {
            for sub in adb::all_sub_accounts_recursive_ids(pool, aid).await? {
                if seen.insert(sub) {
                    ids.push(sub);
                }
            }
        }
    }

    let enrolled = canvas_db::auth_admin_rows::enrolled_course_accounts_for_creation(pool, me).await?;
    let without = canvas_db::auth_admin_rows::self_creation_roots_without_enrollments(pool, me).await?;
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: enrolled.iter().flat_map(|&(a, r, _)| [AccountId(a), AccountId(r)]).collect(),
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let include_here: Vec<bool> = perm.ask(|p| {
        enrolled.iter().map(|&(id, root, teacher)| {
            let setting = if teacher { "teachers_can_create_courses_anywhere" } else { "students_can_create_courses_anywhere" };
            let account = p.account(AccountId(id));
            p.account(AccountId(root)).settings.not_false(setting)
                || p.active_k5_enrollments(UserId(me))
                || p.grants(account, Some(UserId(me)), "manage_courses_admin")
                || p.grants(account, Some(UserId(me)), "create_courses")
        }).collect()
    }).await?;
    let site = crate::site_admin::id(&call.ctx).await?;
    let enhanced = perm.feature_enabled_account(site, "enhanced_course_creation_account_fetching").await?;
    let mut roots = HashSet::new();
    for ((account, root, _), here) in enrolled.into_iter().zip(include_here)
        .chain(without.into_iter().map(|root| ((root, root, false), false)))
    {
        if roots.insert(root) {
            let row = adb::find_account(pool, root).await?.ok_or(Fallback::NOT_FOUND)?;
            let manual = accounts_api::manual_course_account(&call, &row).await.map_err(Fallback::after_write)?;
            if seen.insert(manual.id) {
                ids.push(manual.id);
            }
        }
        if here && seen.insert(account) {
            ids.push(account);
        }
    }

    let Some(page) = Page::from_params(&call.params, ids.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let slice = page.slice(&ids);
    let link = page.link_header(
        &format!("{}/api/v1/course_creation_accounts", call.origin),
        &call.params,
    );
    let mut body = accounts_api::render_accounts_list(&call, slice, &[], false).await.map_err(Fallback::after_write)?;
    if enhanced {
        for (value, id) in body.iter_mut().zip(slice) {
            value["adminable"] = json!(adminable.contains(id));
        }
    }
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
        .map_err(crate::api::raised::db_err)?;
    let ada = flag_env
        .feature_enabled(&acct_target, "ada_chatbot")
        .await
        .map_err(crate::routes::courses::flag_error)?;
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
    let help_link_name = str_setting("help_link_name").unwrap_or_else(|| crate::i18n::t_inferred(crate::api::locale::current(), "Help", &[]));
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
    let tos = adb::find_terms_of_service(pool, root_id).await?.ok_or_else(|| Fallback::nil_method("attributes"))?;
    let tos_full = adb::find_terms_of_service_full(pool, root_id).await?
        .ok_or_else(|| Fallback::nil_method("attributes"))?;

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
    let headers = req.headers().clone();
    crate::routes::auth::login_redirect::serve_user(app, req, move |req| {
        reports_page(req, account_id, headers)
    })
    .await
}

async fn reports_page(req: Req, account_raw: String, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    let shell = Shell::load(&req).await?;
    let acct = match super::page_account(&req, &shell, &account_raw, &headers).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    let account_id = acct.id;
    let pool = req.ctx.app.db.default_pool();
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
        .map_err(crate::api::raised::db_err)?;
    let new_ui = flag_env
        .feature_enabled(&root_target, "new_account_reports_ui")
        .await
        .map_err(crate::routes::courses::flag_error)?;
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
        return render_unauthorized_html(&req, &shell, ctx).await;
    }
    let acct_name = acct.name.unwrap_or_default();
    let page = ctx.page(HtmlPage {
        title: Some(format!("Reports: {acct_name}")),
        active_tab: Some("account_reports".into()),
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
    let headers = req.headers().clone();
    crate::routes::auth::login_redirect::serve_user(app, req, move |req| {
        eportfolio_moderation_page(req, account_id, headers)
    })
    .await
}

async fn eportfolio_moderation_page(req: Req, account_raw: String, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    let shell = Shell::load(&req).await?;
    let account_id = match super::page_account_id(&req, &shell, &account_raw, &headers).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let ctx = AccountShell::load(&req, &shell, account_id, &["moderate_user_content"]).await?;
    if !ctx.can("moderate_user_content") {
        return render_unauthorized_html(&req, &shell, ctx).await;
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
        active_tab: Some("eportfolio_moderation".into()),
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
    let xhr = page::error_pages::is_xhr(req.headers());
    api::serve(app, req, move |call| {
        turnitin_confirmation_action(call, account_id, lang, xhr)
    })
    .await
}

async fn turnitin_confirmation_action(
    call: Call,
    raw_account: String,
    lang: Option<String>,
    xhr: bool,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if call.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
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
    crate::after_write::note_error_at(page::error_pages::ErrorAt::new("Account", account.id, None));
    if !allowed {
        return Err(Fallback::UNAUTHORIZED);
    }

    let host = match call.params.get("turnitin_host").filter(|v| !v.trim().is_empty()) {
        Some(raw) => crate::ruby_uri::validated_host(raw).ok_or_else(|| crate::ruby_uri::invalid_host_error(raw))?,
        None => "api.turnitin.com".to_owned(),
    };
    let success = match (call.params.get("turnitin_account_id"), call.params.get("turnitin_shared_secret")) {
        (Some(id), Some(secret)) => {
            let path = test_settings_path(id, secret, call.ctx.clock.now_naive());
            crate::canvas_http::verified_get(&host, &path).await.is_ok_and(|body| turnitin_success(&body))
        }
        _ => false,
    };
    Ok(crate::routes::auth::login_redirect::cache_buster(xhr, call.json(json!({ "success": success }))))
}

/// Turnitin::Client#testSettings sends createTeacher for the test user.
/// The digest covers unescaped values in Turnitin's fixed key order.
fn test_settings_path(account: &str, secret: &str, now: chrono::NaiveDateTime) -> String {
    let gmtime = now.format("%Y%m%d%H%M").to_string();
    let time = &gmtime[..11];
    let uid = format!("{account}_admin_test");
    let email = "admin_test@null.instructure.example.com";
    let signed = format!("{account}1021{time}{email}Admin{uid}Test2{secret}");
    let digest = crate::file_store::md5_hex(signed.as_bytes());
    let mut path = String::from("/api.asp?");
    for (key, value) in [
        ("utp", "2"), ("gmtime", time), ("fid", "1"), ("fcmd", "2"), ("encrypt", "0"),
        ("aid", account), ("src", "15"), ("dis", "1"), ("uid", &uid), ("uem", email),
        ("ufn", "Admin"), ("uln", "Test"), ("md5", &digest),
    ] {
        path.push_str(&format!("&{key}={}", api::params::cgi_escape(value)));
    }
    path
}

fn turnitin_success(body: &[u8]) -> bool {
    let Ok(xml) = std::str::from_utf8(body) else { return false; };
    let Ok(document) = roxmltree::Document::parse(xml) else { return false; };
    let root = document.root_element();
    root.has_tag_name("returndata") && root.children().find(|node| node.has_tag_name("rcode"))
        .and_then(|node| node.text()).is_some_and(|s| (1..=99).contains(&api::paginate::ruby_to_i(s)))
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
    let xhr = page::error_pages::is_xhr(req.headers());
    let res = api::serve(app, req, move |call| {
        statistics_graph_action(call, account_id, raw_attr, accept_csv, lang)
    })
    .await;
    crate::routes::auth::login_redirect::cache_buster_after_action(xhr, res)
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
            crate::routes::auth::login_redirect::cache_buster(false, plain_401("Unauthorized"))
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
            return Err(Fallback::nil_method("each"));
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
    let headers = req.headers().clone();
    crate::routes::auth::login_redirect::serve_user(app, req, move |req| {
        confirm_delete_user_page(req, account_id, headers, user_id)
    })
    .await
}

pub(super) async fn can_remove_user(
    ctx: &crate::ctx::Ctx,
    site_admin: i64,
    account_id: i64,
    me: i64,
    target_uid: i64,
    pseudonyms: &[edb::RemovePseudonym],
) -> Result<bool, Fallback> {
    let pool = ctx.app.db.default_pool();
    // User#allows_user_to_remove_from_account? checks the first visible
    // pseudonym by position/id, or builds an unsaved one for this account.
    let check = pseudonyms.first();
    let login_account = check.map_or(account_id, |ps| ps.account_id);
    let scope = GroupScope {
        users: vec![UserId(me), UserId(target_uid)],
        accounts: vec![
            AccountId(login_account),
            AccountId(site_admin),
            AccountId(ctx.domain_root_account.id),
        ],
        ..Default::default()
    };
    let facts = canvas_policy::enrollment_facts::load_groups(pool, &scope).await?;
    let mut flags = crate::policy_flags::PolicyFlags::new(&ctx.app.flags);
    let flag_env = FlagEnv {
        pool,
        registry: &ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(ctx.domain_root_account.id),
        local: ctx.app.test_mode,
    };
    let now = ctx.clock.now_naive();
    let (update, manage_sis) = flags
        .settle(&flag_env, |features| {
            let p = canvas_policy::Policy::new(&facts, features, now);
            let a = p.account(AccountId(login_account));
            let logins = p.grants(a, Some(UserId(me)), "manage_user_logins");
            let subset =
                p.has_subset_of_account_permissions(UserId(target_uid), Some(UserId(me)), AccountId(login_account));
            let read = p
                .facts
                .users
                .get(&UserId(target_uid))
                .is_some_and(|u| p.grants(u, Some(UserId(me)), "read"));
            let upd = logins && subset && read;
            (upd, upd && p.grants(a, Some(UserId(me)), "manage_sis"))
        })
        .await?;
    let delete = if check.is_some_and(|ps| ps.sis_user_id.is_some()) { manage_sis } else { update };
    Ok(delete && (manage_sis || !edb::has_active_sis_pseudonym(pool, account_id, me).await?))
}

async fn confirm_delete_user_page(
    req: Req,
    account_raw: String, headers: axum::http::HeaderMap,
    user_raw: String,
) -> Result<Response, Fallback> {
    let shell = Shell::load(&req).await?;
    let acct = match super::page_account(&req, &shell, &account_raw, &headers).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    let account_id = acct.id;
    let pool = req.ctx.app.db.default_pool();
    let ctx = AccountShell::load(&req, &shell, account_id, &[]).await?;
    let me = shell.user.id;
    let target = if acct.is_root() {
        crate::api::find::user_id(pool, req.ctx.domain_root_account.id, Some(me), &user_raw).await?
    } else {
        None
    };
    let user = match target {
        Some(uid) => canvas_db::users::profile(pool, uid).await?,
        None => None,
    };
    let (Some(target_uid), Some(user)) = (target, user) else {
        return page::error_pages::not_found_in_context(&req, &shell, &headers, ctx.page(HtmlPage::default())).await;
    };
    if !edb::user_associated_with_account(pool, account_id, target_uid).await? {
        return Ok(redirect::found(&format!("{}/accounts/{account_id}", req.base_url())));
    }

    let pseudonyms = edb::active_pseudonyms_for_user(pool, target_uid).await?;
    let allowed = can_remove_user(&req.ctx, shell.site_admin, account_id, me, target_uid, &pseudonyms).await?;
    if !allowed {
        // nothing called `js_env` before the 401
        let wrap = Box::new(move |p: HtmlPage| HtmlPage { js_env_from_view: true, ..ctx.page(p) });
        return crate::routes::groups_collab::pages::render_unauthorized_page(&req, &shell, &headers, wrap, None, None, false)
            .await;
    }
    let acct_name = html_esc(acct.name.as_deref().unwrap_or(""));
    let user_name = html_esc(user.name.as_deref().unwrap_or(""));
    // `form_for` emits a token only while forgery protection is on
    let csrf_input = if req.ctx.csrf.protect {
        let token = crate::session::masked_csrf_token(&req.ctx.csrf.token);
        format!(r#"<input type="hidden" name="authenticity_token" value="{}" autocomplete="off" />"#, html_esc(&token))
    } else {
        String::new()
    };
    let action_url = format!("{}/accounts/{account_id}/users/{target_uid}", req.base_url());
    let cancel_url = format!("{}/accounts/{account_id}", req.base_url());
    let content = format!(
        "<h2>Confirm Delete {user_name} from {acct_name}</h2>\n\n\
         <form action=\"{action_url}\" accept-charset=\"UTF-8\" method=\"post\">\
         <input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" />\
         <input type=\"hidden\" name=\"_method\" value=\"delete\" autocomplete=\"off\" />\
         {csrf_input}\n\
           Are you sure you want to delete this user from the account {acct_name}?\n\
           This will remove the user&#39;s data (including grades) from all\n\
           courses and groups.  This process cannot be undone.\n\n\
           <div class=\"form-actions\">\n\
             <a href=\"{cancel_url}\" class=\"btn\">Cancel</a>\n\
             <button type=\"submit\" class=\"btn btn-primary\">Delete {user_name}</button>\n\
           </div>\n\
         </form>"
    );
    let page = ctx.page(HtmlPage {
        title: Some("Confirm Delete".into()),
        js_env_from_view: true,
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
        .map_err(Fallback::after_write)?;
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
        .map_err(Fallback::after_write)?;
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
    .await.map_err(Fallback::after_write)?
    .ok_or_else(|| Fallback::after_write(canvas_db::Error::RowNotFound))?;
    Ok(call.json(val))
}

#[cfg(test)]
mod turnitin_table_tests {
    use super::*;

    #[test]
    fn signed_teacher_test_request() {
        // Turnitin::Client#request_md5 with the gmtime field fixed.
        let now = chrono::NaiveDate::from_ymd_opt(2026, 12, 12).unwrap().and_hms_opt(7, 31, 0).unwrap();
        let path = test_settings_path("123", "fixture", now);
        assert!(path.ends_with("&md5=4122f9c1f026aeb9d16281176ef27f57"));
        assert!(!path.contains("fixture"));
        assert!(turnitin_success(b"<returndata><rcode>1</rcode></returndata>"));
        assert!(!turnitin_success(b"<returndata><rcode>100</rcode></returndata>"));
        assert!(!turnitin_success(b"<other><rcode>1</rcode></other>"));
    }
}
