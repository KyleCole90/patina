//! `BrandConfigsController` outside `new` (`pages::theme_editor`):
//! - `GET /accounts/:id/theme-preview` (`show`, the theme editor's preview frame)
//! - `GET /accounts/:id/brand_configs` (`index`, the Themes page)
//! - `POST /accounts/:id/brand_configs` (`create`: the preview's config and
//!   its `save_and_sync_to_s3!` job, which Rails' job worker runs)
//! - `DELETE /accounts/:id/brand_configs` (`destroy`)
//! - `POST /accounts/:id/brand_configs/save_to_user_session` and `save_to_account`
//!
//! Every action runs `require_account_context`, `require_account_management`
//! and (but `destroy`) `require_account_branding`; the refusals stay in Rails.
//! Configs with a parent (a branded parent account), image uploads and
//! sanitized textarea values stay in Rails too.

use crate::page::error_pages::ErrorAt;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::Response;
use canvas_core::id::IDS_PER_SHARD;
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::brand_configs_rows as bdb;
use canvas_jobs::ruby::{self, RubyValue};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, UserId};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::{self, Call, Fallback, Param};
use crate::page::{self, AccountShell, Owner, Page, Req, Shell};
use crate::routes::accounts::{Outcome, Perm, english, resolve_account};
use crate::routes::auth::crypto::random_bytes;
use crate::routes::auth::session_cookie::{SessionHash, SessionVal, marshal_sym_hash};

const OVERRIDES: [&str; 4] = ["js_overrides", "css_overrides", "mobile_js_overrides", "mobile_css_overrides"];

pub async fn show(State(app): State<AppState>, Path(account_id): Path<String>, req: Request) -> Response {
    page::serve(app, req, move |req| preview_page(req, account_id)).await
}

pub async fn index(State(app): State<AppState>, Path(account_id): Path<String>, req: Request) -> Response {
    page::serve(app, req, move |req| index_page(req, account_id)).await
}

pub async fn create(State(app): State<AppState>, Path(account_id): Path<String>, req: Request) -> Response {
    let headers = req.headers().clone();
    api::serve_json(app, req, move |call| async move {
        // the theme editor's Cancel submits a form with `_method=delete`
        // (`Rack::MethodOverride`)
        if call.params.get("_method").is_some_and(|m| m.eq_ignore_ascii_case("delete")) {
            return session_action(call, account_id, headers, Action::Destroy).await;
        }
        if call.params.get("_method").is_some() {
            return Err(Fallback("brand_configs _method override"));
        }
        let lang = headers.get(header::ACCEPT_LANGUAGE).and_then(|v| v.to_str().ok()).map(str::to_string);
        create_action(call, account_id, lang).await
    })
    .await
}

pub async fn destroy(State(app): State<AppState>, Path(account_id): Path<String>, req: Request) -> Response {
    let headers = req.headers().clone();
    api::serve(app, req, move |call| session_action(call, account_id, headers, Action::Destroy)).await
}

pub async fn save_to_user_session(State(app): State<AppState>, Path(account_id): Path<String>, req: Request) -> Response {
    let headers = req.headers().clone();
    api::serve(app, req, move |call| session_action(call, account_id, headers, Action::SaveToUserSession)).await
}

pub async fn save_to_account(State(app): State<AppState>, Path(account_id): Path<String>, req: Request) -> Response {
    let headers = req.headers().clone();
    api::serve_json(app, req, move |call| session_action(call, account_id, headers, Action::SaveToAccount)).await
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

/// `require_account_context`, `require_account_management` and
/// `require_account_branding` for the HTML pages.
async fn page_gate(req: &Req, shell: &Shell, raw: &str) -> Result<(AccountShell, canvas_db::accounts_rows::AccountRow), Fallback> {
    if shell.fake_student() {
        return Err(Fallback("student view user"));
    }
    // `require_account_context`: `api_find(Account.active, id)`
    let account_id = if raw == "self" {
        shell.root.id
    } else {
        let pool = req.ctx.app.db.default_pool();
        match crate::api::find::plain_id(raw)? {
            Some(id) if canvas_db::accounts_rows::find_account(pool, id).await?.is_some_and(|a| a.workflow_state != "deleted") => id,
            _ => return Err(Fallback::not_found_at(ErrorAt::default())),
        }
    };
    if account_id == shell.site_admin {
        return Err(Fallback("brand_configs on site_admin"));
    }
    let ctx = AccountShell::load(req, shell, account_id, &["manage_account_settings"]).await?;
    if !ctx.can("manage_account_settings") {
        return Err(Fallback::unauthorized_at(ErrorAt { page_no_cache: true, ..ErrorAt::new("Account", account_id, None) }));
    }
    let pool = req.ctx.app.db.default_pool();
    let account = canvas_db::accounts_rows::find_account(pool, account_id)
        .await?
        .ok_or(Fallback("brand_configs missing account"))?;
    branding_allowed(pool, &account).await?;
    Ok((ctx, account))
}

/// `Account#branding_allowed?`: a root account, or a sub-account whose root
/// has `sub_account_includes`. A refusal (a flash and a redirect) stays in Rails.
async fn branding_allowed(pool: &canvas_db::PgPool, account: &canvas_db::accounts_rows::AccountRow) -> Result<(), Fallback> {
    let root_id = account.resolved_root_account_id();
    if root_id == account.id {
        return Ok(());
    }
    let root = canvas_db::accounts_rows::find_account(pool, root_id)
        .await?
        .ok_or(Fallback("brand_configs missing root account"))?;
    if !canvas_policy::facts::Settings::parse(root.settings.as_deref()).truthy("sub_account_includes") {
        return Err(Fallback("brand_configs branding not allowed"));
    }
    Ok(())
}

/// `first_parent_brand_config`: any branded account above this one.
pub(super) async fn no_parent_config(pool: &canvas_db::PgPool, account_id: i64) -> Result<(), Fallback> {
    let site_admin = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
    if bdb::parent_chain_has_brand_config(pool, account_id, site_admin).await? {
        return Err(Fallback("brand_configs parent brand config"));
    }
    Ok(())
}

/// `show`: the static sample page in the account's layout.
async fn preview_page(req: Req, raw: String) -> Result<Response, Fallback> {
    let shell = Shell::load(&req).await?;
    let (ctx, _) = page_gate(&req, &shell, &raw).await?;
    let origin = esc(&format!("{}://{}", req.scheme, req.host));
    let page = ctx.page(Page {
        js_bundles: vec!["theme_preview"],
        css_bundles: vec!["theme_preview"],
        active_tab: Some("brand_configs"),
        content: include_str!("theme_preview.html").replace("{ORIGIN}", &origin),
        // no `js_env` before the view's (layout) one
        js_env_from_view: true,
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

fn fixture(raw: &'static str, cell: &'static std::sync::OnceLock<Value>) -> &'static Value {
    cell.get_or_init(|| serde_json::from_str(raw).expect("brand fixture"))
}

/// `BrandableCSS.all_brand_variable_values(BrandConfig.new)`, dumped from Rails.
fn base_variables() -> &'static Value {
    static V: std::sync::OnceLock<Value> = std::sync::OnceLock::new();
    fixture(include_str!("brand_base_variables.json"), &V)
}

/// `BrandableCSS.variables_map`, dumped from Rails.
fn variables_map() -> &'static Value {
    static V: std::sync::OnceLock<Value> = std::sync::OnceLock::new();
    fixture(include_str!("brand_variable_defaults.json"), &V)
}

/// `BrandConfig#as_json(include_root: false)` from `row_to_json`.
pub(super) fn config_json(raw: &str) -> Result<Value, Fallback> {
    let Value::Object(mut row) = serde_json::from_str::<Value>(raw).map_err(|_| Fallback("brand config row"))? else {
        return Err(Fallback("brand config row"));
    };
    let vars = match row.get("variables").and_then(Value::as_str) {
        // `serialize :variables, type: Hash` loads nil as `{}`
        None => Value::Object(Map::new()),
        Some(y) => {
            let (Yaml::Hash(h) | Yaml::HashWithIndifferentAccess(h)) =
                crate::api::raised::yaml(y)?
            else {
                return Err(Fallback("brand variables shape"));
            };
            let mut m = Map::new();
            for (k, v) in h {
                let ((Yaml::Str(k) | Yaml::Symbol(k)), Yaml::Str(v)) = (k, v) else {
                    return Err(Fallback("brand variable value"));
                };
                m.insert(k, Value::String(v));
            }
            Value::Object(m)
        }
    };
    row.insert("variables".into(), vars);
    if let Some(Value::String(s)) = row.get_mut("created_at") {
        // `row_to_json` timestamps `2026-11-29T20:00:00.123456`: `as_json` in UTC
        if s.len() >= 19 && !s.ends_with('Z') {
            *s = format!("{}Z", &s[..19]);
        }
    }
    Ok(Value::Object(row))
}

/// `index`: the Themes page, for an account with no branded parent.
async fn index_page(mut req: Req, raw: String) -> Result<Response, Fallback> {
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let (ctx, account) = page_gate(&req, &shell, &raw).await?;
    let pool = req.ctx.app.db.default_pool();
    no_parent_config(pool, account.id).await?;
    if shell.k12() {
        return Err(Fallback("brand_configs k12 base config"));
    }
    // `active_brand_config(ignore_parents: true)`
    let active_md5 = match req.ctx.session.as_ref().and_then(|s| s.brand_config.clone()) {
        Some(md5) => md5,
        None if shell.flag(Owner::User, "high_contrast") => None,
        None => account.brand_config_md5.clone(),
    };
    let active = match &active_md5 {
        Some(md5) if !shell.flag(Owner::User, "high_contrast") => match bdb::config_json(pool, md5).await? {
            Some(raw) => config_json(&raw)?,
            None => Value::Null,
        },
        _ => Value::Null,
    };
    let mut shared = vec![];
    for (row, bc) in bdb::visible_shared(pool, account.id).await? {
        let mut m = Map::new();
        m.insert("id".into(), json!(row.id.to_string()));
        m.insert("name".into(), json!(row.name));
        m.insert("account_id".into(), json!(row.account_id.map(|i| i.to_string())));
        m.insert("brand_config_md5".into(), json!(row.brand_config_md5));
        m.insert("created_at".into(), json!(crate::api::json::time(row.created_at.and_utc())));
        m.insert("updated_at".into(), json!(crate::api::json::time(row.updated_at.and_utc())));
        m.insert("brand_config".into(), match bc { Some(raw) => config_json(&raw)?, None => Value::Null });
        shared.push(Value::Object(m));
    }
    let mut env = Map::new();
    env.insert(
        "brandConfigStuff".into(),
        json!({
            "baseBrandableVariables": base_variables(),
            "brandableVariableDefaults": variables_map(),
            "accountID": account.id.to_string(),
            "sharedBrandConfigs": shared,
            "activeBrandConfig": active,
        }),
    );
    let l = shell.locale.as_str();
    let themes = crate::i18n::t_inferred(l, "Themes", &[]);
    let title = crate::i18n::join_title(l, &[&themes, account.name.as_deref().unwrap_or("")]);
    let page = ctx.page(Page {
        title: Some(title),
        crumbs: vec![page::Crumb::text(themes)],
        css_bundles: vec!["brand_config_index"],
        js_bundles: vec!["brand_configs"],
        active_tab: Some("brand_configs"),
        instui_topnav: true,
        env,
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

/// The account, after `require_account_management` and (unless `destroy`)
/// `require_account_branding`.
async fn call_gate(call: &Call, raw: &str, branding: bool) -> Result<canvas_db::accounts_rows::AccountRow, Fallback> {
    // `require_user` answers before `require_account_context`
    if call.ctx.login.is_none() {
        return Err(Fallback("brand_configs without a login"));
    }
    let account = match resolve_account(call, raw).await? {
        Ok(a) => a,
        Err(_) => return Err(Fallback::not_found_at(ErrorAt::default())),
    };
    let pool = call.ctx.app.db.default_pool();
    let site_admin = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
    if site_admin == Some(account.id) {
        return Err(Fallback("brand_configs on site_admin"));
    }
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        accounts: vec![AccountId(account.id), AccountId(account.resolved_root_account_id())],
        ..Default::default()
    };
    let mut perm = Perm::load(call, &scope).await?;
    if !perm.ask(|p| p.grants(p.account(AccountId(account.id)), me.map(UserId), "manage_account_settings")).await? {
        return Err(Fallback::unauthorized_at(ErrorAt { page_no_cache: true, ..ErrorAt::new("Account", account.id, None) }));
    }
    if branding {
        branding_allowed(pool, &account).await?;
    }
    Ok(account)
}

/// Ruby's `String#inspect` for the strings it leaves unescaped; `None` otherwise.
fn inspect(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let plain = b.iter().enumerate().all(|(i, &c)| {
        (0x20..0x7f).contains(&c)
            && c != b'"'
            && c != b'\\'
            && !(c == b'#' && matches!(b.get(i + 1), Some(b'{' | b'$' | b'@')))
    });
    plain.then(|| format!("\"{s}\""))
}

/// `create`: `process_variables`, `BrandConfig.for`, and for a new config its
/// row, a `Progress` and the `save_and_sync_to_s3!` job.
async fn create_action(call: Call, raw: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let account = call_gate(&call, &raw, true).await?;
    let pool = call.ctx.app.db.default_pool();
    no_parent_config(pool, account.id).await?;
    let map = variables_map().as_object().ok_or(Fallback("brand variables map"))?;
    let mut vars: Vec<(String, String)> = vec![];
    match call.params.value("brand_config").and_then(|b| b.get("variables")) {
        None | Some(Param::Null) => {}
        Some(Param::Hash(h)) => {
            for (k, v) in h {
                let Some(conf) = map.get(k) else { continue };
                let v = match v {
                    Param::Str(s) => s.clone(),
                    Param::Null => continue,
                    _ => return Err(Fallback("brand_configs variable shape")),
                };
                if v.is_empty() {
                    continue;
                }
                if conf["type"] == "textarea" {
                    return Err(Fallback("brand_configs sanitized textarea"));
                }
                vars.push((k.clone(), v));
            }
        }
        Some(_) => return Err(Fallback("brand_configs variables shape")),
    }
    let mut overrides: Vec<Option<String>> = vec![];
    for k in OVERRIDES {
        overrides.push(match call.params.value(k) {
            None | Some(Param::Null) => None,
            Some(Param::Str(s)) => Some(s.clone()),
            Some(_) => return Err(Fallback("brand_configs override upload")),
        });
    }
    let variables = (call.params.value("brand_config").and_then(|b| b.get("variables")).is_some()).then_some(&vars);
    let default = vars.is_empty() && overrides.iter().all(|o| o.as_deref().is_none_or(|s| s.trim().is_empty()));
    let empty_config = json!({
        "md5": null, "variables": {}, "share": false, "name": null, "created_at": null,
        "js_overrides": null, "css_overrides": null, "mobile_js_overrides": null,
        "mobile_css_overrides": null, "parent_md5": null,
    });
    if default {
        // `BrandConfig.default`: a new, empty config
        return Ok(call.json(json!({ "brand_config": empty_config })));
    }
    if overrides.iter().any(|o| o.as_deref().is_some_and(|s| !s.is_empty())) {
        return Err(Fallback("brand_configs css/js overrides"));
    }
    // `md5_for`: `variables.to_s` (no spaces around `=>`), parent and overrides
    let vars_s = match variables {
        None => String::new(),
        Some(v) => {
            let mut parts = vec![];
            for (k, val) in v {
                parts.push(format!("{}=>{}", inspect(k).ok_or(Fallback("brand_configs inspect"))?, inspect(val).ok_or(Fallback("brand_configs inspect"))?));
            }
            format!("{{{}}}", parts.join(", "))
        }
    };
    let md5 = crate::file_store::md5_hex(vars_s.as_bytes());
    if let Some(existing) = bdb::config_json(pool, &md5).await? {
        return Ok(call.json(json!({ "brand_config": config_json(&existing)? })));
    }
    let mut json_cfg = empty_config.clone();
    json_cfg["md5"] = json!(md5);
    json_cfg["variables"] = Value::Object(vars.iter().map(|(k, v)| (k.clone(), json!(v))).collect());
    for (k, o) in OVERRIDES.iter().zip(&overrides) {
        json_cfg[*k] = json!(o);
    }
    let yaml_vars = variables.map(|v| {
        // `BrandConfig.for` takes `attrs.with_indifferent_access`
        yaml::encode(&Yaml::HashWithIndifferentAccess(v.iter().map(|(k, val)| (Yaml::Str(k.clone()), Yaml::Str(val.clone()))).collect()))
    });
    let me = call.ctx.login.as_ref().map(|l| l.user.id).ok_or(Fallback("brand_configs without a user"))?;
    let now = call.ctx.clock.now_naive();
    let mut conn = pool.acquire().await.map_err(Fallback::after_write)?;
    bdb::insert_config(&mut conn, &md5, yaml_vars.as_deref(), &overrides, now).await?;
    let id = bdb::create_progress(&mut conn, me, "User", me, "brand_config_save_and_sync_to_s3", None, now).await?;
    let progress = progress_row(&mut conn, id).await.map_err(crate::api::Fallback::after_write)?;
    let shard = canvas_db::default_shard_id(pool).await?;
    let mut opts = ruby::progress_job_options(ruby::shard_id_from_default(shard));
    opts.priority = canvas_jobs::queue::priority::HIGH;
    ruby::progress_process_job(
        &mut conn,
        &progress,
        ruby::Target::ActiveRecordKey { class: "BrandConfig".into(), key: md5.clone() },
        "save_and_sync_to_s3!",
        vec![],
        vec![],
        opts,
        false,
        now,
    )
    .await
    .map_err(Fallback::after_write)?;
    Ok(call.json(json!({ "brand_config": json_cfg, "progress": progress_json(&progress, &call.origin) })))
}

async fn progress_row(conn: &mut canvas_db::PgConnection, id: i64) -> Result<canvas_jobs::progress::Progress, Fallback> {
    canvas_jobs::progress::find(conn, id).await.map_err(Fallback::after_write)?.ok_or(Fallback("progress row"))
}

fn progress_json(p: &canvas_jobs::progress::Progress, origin: &str) -> Value {
    let t = |dt: chrono::NaiveDateTime| crate::api::json::time(dt.and_utc());
    json!({
        "id": p.id, "context_id": p.context_id, "context_type": p.context_type, "user_id": p.user_id,
        "tag": p.tag, "completion": p.completion, "workflow_state": p.workflow_state,
        "created_at": t(p.created_at), "updated_at": t(p.updated_at), "message": p.message,
        "url": format!("{origin}/api/v1/progress/{}", p.id),
    })
}

enum Action {
    Destroy,
    SaveToUserSession,
    SaveToAccount,
}

/// The `session[:brand_config]` actions.
async fn session_action(call: Call, raw: String, headers: HeaderMap, action: Action) -> Outcome {
    let lang = headers.get(header::ACCEPT_LANGUAGE).and_then(|v| v.to_str().ok()).map(str::to_string);
    let account = call_gate(&call, &raw, !matches!(action, Action::Destroy)).await?;
    let pool = call.ctx.app.db.default_pool();
    let (mut session, before) = load_session(&call, &headers).await?;
    let old = session.delete("brand_config");
    let old_md5 = match &old {
        None | Some(SessionVal::Nil) => None,
        Some(h @ SessionVal::Hash(..)) => match sym_get(h, "md5") {
            Some(SessionVal::Nil) | None => None,
            Some(v) => Some(v.as_str().ok_or(Fallback("brand_configs session shape"))?),
        },
        Some(_) => return Err(Fallback("brand_configs session shape")),
    };
    let old_type = old.as_ref().and_then(|h| sym_get(h, "type")).cloned();
    match action {
        Action::Destroy => {
            english(&call, lang.as_deref()).await?;
            if !session.flash_keep_set("notice", "Theme editor changes have been cancelled.") {
                return Err(Fallback("brand_configs session flash"));
            }
            if let Some(md5) = &old_md5 {
                bdb::destroy_if_unused(pool, md5).await?;
            }
            redirect(&call, session, before, &format!("{}/accounts/{}/brand_configs", call.origin, account.id)).map_err(Fallback::after_write)
        }
        // write-safety-reset: the writes above are in the other arms
        Action::SaveToUserSession => {
            let new = match call.params.value("brand_config_md5") {
                Some(Param::Str(s)) if s.is_empty() => {
                    no_parent_config(pool, account.id).await?;
                    Some((None, "default"))
                }
                Some(Param::Str(s)) => {
                    // `BrandConfig.find` raises for an unknown md5
                    if bdb::config_json(pool, s).await?.is_none() {
                        return Err(Fallback("brand_configs unknown md5"));
                    }
                    Some((Some(s.clone()), "base"))
                }
                None | Some(Param::Null) => None,
                Some(_) => return Err(Fallback("brand_configs md5 shape")),
            };
            let new_md5 = new.as_ref().and_then(|(m, _)| m.clone());
            match &new {
                Some((m, t)) => session.set(
                    "brand_config",
                    marshal_sym_hash(vec![
                        ("md5", m.as_deref().map_or(SessionVal::Nil, SessionVal::str_utf8)),
                        ("type", SessionVal::Symbol((*t).into())),
                    ]),
                ),
                None => session.set("brand_config", SessionVal::Nil),
            }
            if session.get("flash").is_some() {
                return Err(Fallback("brand_configs session flash"));
            }
            if let Some(md5) = &old_md5
                && Some(md5) != new_md5.as_ref()
            {
                bdb::destroy_if_unused(pool, md5).await?;
            }
            redirect(&call, session, before, &format!("{}/accounts/{}/theme_editor", call.origin, account.id)).map_err(Fallback::after_write)
        }
        // write-safety-reset: the writes above are in the other arms
        Action::SaveToAccount => {
            english(&call, lang.as_deref()).await?;
            let new_md5 = match (&old, &old_type) {
                (None | Some(SessionVal::Nil), _) => None,
                (_, Some(SessionVal::Symbol(t))) if t == "default" => None,
                _ => old_md5.clone(),
            };
            if let Some(md5) = &new_md5
                && bdb::config_json(pool, md5).await?.is_none()
            {
                return Err(Fallback("brand_configs unknown md5"));
            }
            let me = call.ctx.login.as_ref().map(|l| l.user.id).ok_or(Fallback("brand_configs without a user"))?;
            let now = call.ctx.clock.now_naive();
            let shard = canvas_db::default_shard_id(pool).await?;
            let root_gid = shard * IDS_PER_SHARD + account.resolved_root_account_id();
            let tag = format!("brand_config_regenerate_for_{root_gid}");
            let mut conn = pool.acquire().await.map_err(crate::api::Fallback::after_write)?;
            let id = bdb::create_progress(&mut conn, account.id, "Account", me, &tag, Some("Regenerating themes..."), now).await?;
            let progress = progress_row(&mut conn, id).await.map_err(crate::api::Fallback::after_write)?;
            let mut opts = ruby::progress_job_options(ruby::shard_id_from_default(shard));
            opts.priority = canvas_jobs::queue::priority::HIGH;
            opts.singleton = Some(tag);
            let bc = new_md5.as_ref().map_or(RubyValue::Nil, |m| RubyValue::ActiveRecordKey { class: "BrandConfig".into(), key: m.clone() });
            ruby::progress_process_job(
                &mut conn,
                &progress,
                ruby::Target::Class("BrandConfigRegenerator".into()),
                "process_sync",
                vec![RubyValue::ActiveRecord { class: "Account".into(), id: account.id }, bc],
                vec![],
                opts,
                false,
                now,
            )
            .await
            .map_err(Fallback::after_write)?;
            let progress = progress_row(&mut conn, progress.id)
                .await
                .map_err(crate::api::Fallback::after_write)?;
            if let Some(md5) = &account.brand_config_md5 {
                bdb::destroy_if_unused(pool, md5).await?;
            }
            let body = json!({ "subAccountProgresses": [progress_json(&progress, &call.origin)] });
            let mut res = call.json(body);
            write_session(&call, &mut res, session, before)
                .map_err(crate::api::Fallback::after_write)?;
            Ok(res)
        }
    }
}

fn sym_get<'a>(h: &'a SessionVal, key: &str) -> Option<&'a SessionVal> {
    let SessionVal::Hash(entries, _) = h else { return None };
    entries.iter().find_map(|(k, v)| matches!(k, SessionVal::Symbol(s) if s == key).then_some(v))
}

type Entries = Option<Vec<(SessionVal, SessionVal)>>;

/// The request's session (as `microfrontends::load`), with `load_user`'s
/// `session[:user_id]`, and its entries as sent.
async fn load_session(call: &Call, headers: &HeaderMap) -> Result<(SessionHash, Entries), Fallback> {
    let key = call.ctx.app.cookie_key.as_ref().ok_or(Fallback("session without a cookie key"))?;
    if !call.ctx.app.test_mode {
        return Err(Fallback("session cookie outside test mode"));
    }
    let now = call.ctx.clock.now().timestamp();
    let mut session = SessionHash::from_headers_with_expiry(key, headers, now, call.ctx.session_expire_after);
    if session.entries.is_empty()
        && headers.get_all(header::COOKIE).iter().any(|v| v.to_str().is_ok_and(|v| v.contains(crate::session::COOKIE)))
    {
        // a cookie the store rejected (expired or unreadable): Rails resets it
        return Err(Fallback("brand_configs unreadable session"));
    }
    let before = (!session.entries.is_empty()).then(|| session.entries.clone());
    session.ensure_session_id();
    if let Some(login) = &call.ctx.login {
        let shard = canvas_db::default_shard_id(call.ctx.app.db.default_pool()).await?;
        session.set_i64("user_id", shard * IDS_PER_SHARD + login.user.id);
    }
    Ok((session, before))
}

/// The session cookie (when changed), `log_session_id` and `_csrf_token`.
fn write_session(call: &Call, res: &mut Response, mut session: SessionHash, before: Entries) -> Result<(), Fallback> {
    let key = call.ctx.app.cookie_key.as_ref().ok_or(Fallback("session without a cookie key"))?;
    let now = call.ctx.clock.now().timestamp();
    let sid = session.ensure_session_id();
    let h = res.headers_mut();
    if before.as_ref() != Some(&session.entries) {
        h.append(header::SET_COOKIE, session.to_set_cookie(key, now));
    }
    let log = HeaderValue::from_str(&format!("log_session_id={sid}; path=/; httponly")).map_err(|_| Fallback("session cookie"))?;
    h.append(header::SET_COOKIE, log);
    let masked = canvas_core::csrf::mask(&call.ctx.csrf.token, random_bytes::<{ canvas_core::csrf::TOKEN_LEN }>());
    let cookie: String = form_urlencoded::byte_serialize(masked.as_bytes()).collect();
    h.append(header::SET_COOKIE, HeaderValue::from_str(&format!("_csrf_token={cookie}; path=/")).map_err(|_| Fallback("csrf cookie"))?);
    Ok(())
}

fn redirect(call: &Call, session: SessionHash, before: Entries, to: &str) -> Outcome {
    let mut res = crate::redirect::found(to);
    write_session(call, &mut res, session, before)?;
    Ok(res)
}
