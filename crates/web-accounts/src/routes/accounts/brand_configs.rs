//! `BrandConfigsController` outside `new` (`pages::theme_editor`):
//! - `GET /accounts/:id/theme-preview` (`show`, the theme editor's preview frame)
//! - `GET /accounts/:id/brand_configs` (`index`, the Themes page)
//! - `POST /accounts/:id/brand_configs` (`create`: the preview's config and
//!   its `save_and_sync_to_s3!` job, which Rails' job worker runs)
//! - `DELETE /accounts/:id/brand_configs` (`destroy`)
//! - `POST /accounts/:id/brand_configs/save_to_user_session` and `save_to_account`
//!
//! Every action runs `require_account_context`, `require_account_management`
//! and (except `destroy`) `require_account_branding`.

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
use crate::routes::auth::session_cookie::{SessionHash, SessionVal, marshal_sym_hash};

const OVERRIDES: [&str; 4] = ["js_overrides", "css_overrides", "mobile_js_overrides", "mobile_css_overrides"];

pub async fn show(State(app): State<AppState>, Path(account_id): Path<String>, req: Request) -> Response {
    crate::routes::auth::login_redirect::serve_user(app, req, move |req| preview_page(req, account_id)).await
}

pub async fn index(State(app): State<AppState>, Path(account_id): Path<String>, req: Request) -> Response {
    crate::routes::auth::login_redirect::serve_user(app, req, move |req| index_page(req, account_id)).await
}

pub async fn create(State(app): State<AppState>, Path(account_id): Path<String>, req: Request) -> Response {
    let (mut parts, body) = req.into_parts();
    let req = Request::from_parts(parts.clone(), body);
    api::serve_json(app, req, move |call| async move {
        // Rack::MethodOverride reads POST form data, not a JSON attribute.
        let headers = &parts.headers;
        let form = headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.starts_with("application/x-www-form-urlencoded") || v.starts_with("multipart/form-data"));
        if form && let Some(method) = call.params.get("_method") {
            match method.to_ascii_uppercase().as_str() {
                "DELETE" => return session_action(call, account_id, parts.headers, Action::Destroy).await,
                "GET" | "HEAD" => {
                    parts.method = axum::http::Method::GET;
                    return index_page(Req::from_parts(call.ctx, &parts), account_id).await;
                }
                "PUT" | "PATCH" | "OPTIONS" | "LINK" | "UNLINK" => return Err(Fallback::NO_ROUTE),
                _ => {}
            }
        }
        let lang = headers.get(header::ACCEPT_LANGUAGE).and_then(|v| v.to_str().ok()).map(str::to_string);
        let xhr = headers.get("x-requested-with").and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
        create_action(call, account_id, lang).await.map(|res| {
            crate::routes::auth::login_redirect::cache_buster_after_action(xhr, res)
        })
    })
    .await
}

pub async fn destroy(State(app): State<AppState>, Path(account_id): Path<String>, req: Request) -> Response {
    let headers = req.headers().clone();
    api::serve(app, req, move |call| session_action(call, account_id, headers, Action::Destroy)).await
}

pub async fn save_to_user_session(State(app): State<AppState>, Path(account_id): Path<String>, req: Request) -> Response {
    let headers = req.headers().clone();
    api::serve_json(app, req, move |call| session_action(call, account_id, headers, Action::SaveToUserSession)).await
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
async fn page_gate(
    req: &Req,
    shell: &Shell,
    raw: &str,
) -> Result<Result<(AccountShell, canvas_db::accounts_rows::AccountRow), Response>, Fallback> {
    let account_id = crate::api::find::account_id(&req.ctx, raw)
        .await?
        .ok_or_else(|| Fallback::not_found_at(ErrorAt::default()))?;
    let pool = req.ctx.app.db.default_pool();
    let account = canvas_db::accounts_rows::find_account(pool, account_id)
        .await?
        .filter(|a| a.workflow_state != "deleted")
        .ok_or_else(|| Fallback::not_found_at(ErrorAt::default()))?;
    let ctx = AccountShell::load_or_site_admin(req, shell, account_id, &["manage_account_settings"]).await?;
    if !ctx.can("manage_account_settings") {
        return Err(Fallback::unauthorized_at(ErrorAt { page_no_cache: true, ..ErrorAt::new("Account", account_id, None) }));
    }
    if !branding_allowed(pool, &account).await? {
        return branding_refused(&req.ctx, &req.base_url(), account.id, &shell.locale).map(Err);
    }
    Ok(Ok((ctx, account)))
}

/// `Account#branding_allowed?`: a root account, or a sub-account whose root
/// has `sub_account_includes` (`consortium_parent_account` is a plugin's;
/// `try` answers nil without it).
pub(super) async fn branding_allowed(pool: &canvas_db::PgPool, account: &canvas_db::accounts_rows::AccountRow) -> Result<bool, Fallback> {
    let root_id = account.resolved_root_account_id();
    if root_id == account.id {
        return Ok(true);
    }
    let root = canvas_db::accounts_rows::find_account(pool, root_id)
        .await?
        .ok_or_else(|| Fallback::nil_method("sub_account_includes?"))?;
    Ok(canvas_policy::facts::Settings::parse(root.settings.as_deref()).truthy("sub_account_includes"))
}

/// `require_account_branding`'s refusal: `flash[:error]`, then a redirect
/// to the account that halts the before_actions.
pub(super) fn branding_refused(ctx: &crate::ctx::Ctx, origin: &str, account_id: i64, locale: &str) -> Result<Response, Fallback> {
    let msg = crate::i18n::t_inferred(locale, "You cannot edit themes on this subaccount.", &[]);
    crate::routes::auth::session_cookie::flash_redirect(ctx, &format!("{origin}/accounts/{account_id}"), "error", &msg, false)
}

pub(super) async fn parent_config(ctx: &crate::ctx::Ctx, account_id: i64) -> Result<Option<Value>, Fallback> {
    let pool = ctx.app.db.default_pool();
    let site_admin = crate::site_admin::id(ctx).await?;
    bdb::parent_config(pool, account_id, site_admin).await?.as_deref().map(config_json).transpose()
}

/// `active_brand_config(ignore_parents: true)` still honors a preview
/// selected in the session and the K–12 default.
pub(super) async fn active_config(
    req: &Req,
    shell: &Shell,
    account: &canvas_db::accounts_rows::AccountRow,
) -> Result<Option<Value>, Fallback> {
    if shell.flag(Owner::User, "high_contrast") {
        return Ok(None);
    }
    let pool = req.ctx.app.db.default_pool();
    let md5 = req.ctx.session.as_ref().and_then(|s| s.brand_config.as_ref())
        .unwrap_or(&account.brand_config_md5);
    if let Some(md5) = md5 && let Some(raw) = bdb::config_json(pool, md5).await? {
        return config_json(&raw).map(Some);
    }
    if shell.k12() {
        return Ok(Some(page::brand::k12(pool).await?.json));
    }
    Ok(None)
}

/// `show`: the static sample page in the account's layout.
async fn preview_page(req: Req, raw: String) -> Result<Response, Fallback> {
    let shell = Shell::load(&req).await?;
    let (ctx, _) = match page_gate(&req, &shell, &raw).await? {
        Ok(g) => g,
        Err(res) => return Ok(res),
    };
    let origin = esc(&format!("{}://{}", req.scheme, req.host));
    let page = ctx.page(Page {
        js_bundles: vec!["theme_preview"],
        css_bundles: vec!["theme_preview"],
        active_tab: Some("brand_configs".into()),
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

/// `BrandableCSS.all_brand_variable_values`. The default fixture already
/// contains the resolved asset URLs. Follow references before computing
/// shades so an inherited primary color also changes the primary button.
fn brand_values(config: Option<&Value>) -> Value {
    let mut values = base_variables().clone();
    let Some(vars) = config.and_then(|c| c["variables"].as_object()) else {
        return values;
    };
    let definitions = variables_map().as_object().expect("brand variable map");
    for (key, definition) in definitions {
        let source = definition["default"].as_str().and_then(|s| s.strip_prefix('$'));
        if let Some(value) = vars.get(key).filter(|v| !v.as_str().is_some_and(|s| s.trim().is_empty())) {
            values[key] = value.clone();
        } else if let Some(source) = source {
            values[key] = values[source].clone();
        }
    }
    for key in base_variables().as_object().expect("brand base variables").keys() {
        if definitions.contains_key(key) {
            continue;
        }
        let Some((name, percent)) = key.rsplit_once('-') else { continue };
        let Some((name, operation)) = name.rsplit_once('-') else { continue };
        let amount = percent.parse::<f64>().expect("computed color percentage") / 100.0;
        values[key] = json!(shade(&values[name], operation == "lightened", amount));
    }
    values
}

/// `CanvasColor::Color.parse`, `lighten` and `darken`. The adjustment
/// truncates each channel's delta before applying it. Alpha is unchanged.
fn shade(color: &Value, lighten: bool, amount: f64) -> String {
    static COLORS: std::sync::OnceLock<Value> = std::sync::OnceLock::new();
    let named = fixture(include_str!("brand_named_colors.json"), &COLORS);
    let mut rgba = [255u8; 4];
    if let Some(gray) = color.as_i64() {
        rgba[..3].fill(gray.clamp(0, 255) as u8);
    } else if let Some(s) = color.as_str() {
        let s = named.get(s).and_then(Value::as_str).unwrap_or(s);
        let hex = s.split(|c: char| !c.is_ascii_hexdigit()).find(|part| part.len() >= 3).unwrap_or("");
        let len = hex.len().min(8);
        let width = if len <= 4 { 1 } else { 2 };
        if matches!(len, 3 | 4 | 6 | 8) {
            for (i, channel) in rgba.iter_mut().take(len / width).enumerate() {
                let n = u8::from_str_radix(&hex[i * width..(i + 1) * width], 16).expect("hex channel");
                *channel = if width == 1 { n * 17 } else { n };
            }
        }
    }
    for channel in &mut rgba[..3] {
        if lighten {
            *channel += (f64::from(255 - *channel) * amount) as u8;
        } else {
            *channel -= (f64::from(*channel) * amount) as u8;
        }
    }
    let [r, g, b, a] = rgba;
    let mut result = format!("#{r:02X}{g:02X}{b:02X}");
    if a != 255 {
        result.push_str(&format!("{a:02X}"));
    }
    result
}

/// `BrandableCSS.variables_map`, dumped from Rails.
fn variables_map() -> &'static Value {
    static V: std::sync::OnceLock<Value> = std::sync::OnceLock::new();
    fixture(include_str!("brand_variable_defaults.json"), &V)
}

/// `BrandConfig#as_json(include_root: false)` from `row_to_json`.
pub(super) fn config_json(raw: &str) -> Result<Value, Fallback> {
    // `row_to_json` of a table with no json columns: always a flat object
    let mut row: Map<String, Value> = serde_json::from_str(raw).expect("row_to_json(brand_configs) is a JSON object");
    let vars = match row.get("variables").and_then(Value::as_str) {
        // `serialize :variables, type: Hash` loads nil as `{}`
        None => Value::Object(Map::new()),
        Some(y) => {
            let value = api::raised::yaml(y)?;
            match value {
                Yaml::Nil => json!({}),
                Yaml::Hash(_) | Yaml::HashWithIndifferentAccess(_) => api::raised::yaml_as_json(&value)?,
                _ => return Err(Fallback::raised(
                    "ActiveRecord::SerializationTypeMismatch",
                    "Attribute was supposed to be a Hash".into(),
                )),
            }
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

/// `index`: the Themes page.
async fn index_page(mut req: Req, raw: String) -> Result<Response, Fallback> {
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let (ctx, account) = match page_gate(&req, &shell, &raw).await? {
        Ok(g) => g,
        Err(res) => return Ok(res),
    };
    let pool = req.ctx.app.db.default_pool();
    let base = match parent_config(&req.ctx, account.id).await? {
        Some(config) => Some(config),
        None if shell.k12() => Some(page::brand::k12(pool).await?.json),
        None => None,
    };
    let active = active_config(&req, &shell, &account).await?;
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
            "baseBrandableVariables": brand_values(base.as_ref()),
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
        active_tab: Some("brand_configs".into()),
        instui_topnav: true,
        env,
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

/// The account, after `require_account_management` and (unless `destroy`)
/// `require_account_branding`.
async fn call_gate(
    call: &Call,
    raw: &str,
    branding: bool,
) -> Result<Result<(canvas_db::accounts_rows::AccountRow, i64), Response>, Fallback> {
    // `require_user` answers before `require_account_context`
    let Some(login) = call.ctx.login.as_ref() else {
        return Err(Fallback::LOGIN_REQUIRED);
    };
    let account = match resolve_account(call, raw).await? {
        Ok(a) => a,
        Err(_) => return Err(Fallback::not_found_at(ErrorAt::default())),
    };
    let pool = call.ctx.app.db.default_pool();
    let me = login.user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(account.id), AccountId(account.resolved_root_account_id())],
        ..Default::default()
    };
    let mut perm = Perm::load(call, &scope).await?;
    if !perm.ask(|p| p.grants(p.account(AccountId(account.id)), Some(UserId(me)), "manage_account_settings")).await? {
        return Err(Fallback::unauthorized_at(ErrorAt { page_no_cache: true, ..ErrorAt::new("Account", account.id, None) }));
    }
    if branding && !branding_allowed(pool, &account).await? {
        let locale = crate::api::locale::select(&call.ctx, crate::api::locale::Context::Account(account.id)).await?;
        return branding_refused(&call.ctx, &call.origin, account.id, locale).map(Err);
    }
    Ok(Ok((account, me)))
}

/// `process_variables` filters out unknown and blank values before validating
/// textarea content. The editor also sends image URLs as ordinary strings.
fn process_variables(input: Option<&Param>) -> Result<Param, Fallback> {
    let mut vars = indexmap::IndexMap::new();
    let values = match input {
        None | Some(Param::Null | Param::Bool(false)) => return Ok(Param::Hash(vars)),
        Some(Param::Hash(values)) => values,
        Some(other) => return Err(Fallback::no_method_on("to_unsafe_h", other)),
    };
    for (key, value) in values {
        if value.blank() || matches!(value, Param::Bool(false)) {
            continue;
        }
        let Some(conf) = variables_map().get(key) else { continue };
        let clean = if conf["type"] == "textarea" {
            let Param::Str(text) = value else {
                return Err(Fallback::no_method_on("match?", value));
            };
            if text.bytes().any(|b| matches!(b, 0..=8 | 11 | 12 | 14..=31 | 127)) {
                return Err(Fallback::raised("ActionController::BadRequest", format!("{key} contains invalid characters")));
            }
            if text.chars().count() > 500 {
                return Err(Fallback::raised("ActionController::BadRequest", format!("{key} cannot exceed 500 characters")));
            }
            Param::Str(crate::user_content::sanitize_default(text)?)
        } else {
            value.clone()
        };
        vars.insert(key.clone(), clean);
    }
    Ok(Param::Hash(vars))
}

/// `BrandConfig.for` applies `with_indifferent_access` recursively, including
/// to hashes nested inside an array.
fn indifferent_yaml(value: &Param) -> Yaml {
    match value {
        Param::Hash(values) => Yaml::HashWithIndifferentAccess(
            values.iter().map(|(k, v)| (Yaml::Str(k.clone()), indifferent_yaml(v))).collect(),
        ),
        Param::List(values) => Yaml::Array(values.iter().map(indifferent_yaml).collect()),
        _ => crate::routes::gradebook::json_to_yaml(&value.to_json()),
    }
}

/// `create`: `process_variables`, `BrandConfig.for`, and for a new config its
/// row, a `Progress` and the `save_and_sync_to_s3!` job.
async fn create_action(call: Call, raw: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let (account, me) = match call_gate(&call, &raw, true).await? {
        Ok(g) => g,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let parent = parent_config(&call.ctx, account.id).await?;
    let parent_md5 = parent.as_ref().and_then(|p| p["md5"].as_str());
    crate::after_write::note_error_at(ErrorAt::new("Account", account.id, Some("brand_configs")));
    let variables = process_variables(call.params.value("brand_config").and_then(|b| b.get("variables")))?;
    // ActiveRecord casts the four override columns to strings before hashing.
    let overrides = OVERRIDES.map(|k| match call.params.value(k) {
        None | Some(Param::Null) => None,
        Some(Param::Bool(b)) => Some(if *b { "t" } else { "f" }.to_string()),
        Some(v) => Some(v.ruby_to_s()),
    });
    let default = variables.blank() && overrides.iter().flatten().all(|s| s.trim().is_empty());
    let empty_config = json!({
        "md5": null, "variables": {}, "share": false, "name": null, "created_at": null,
        "js_overrides": null, "css_overrides": null, "mobile_js_overrides": null,
        "mobile_css_overrides": null, "parent_md5": null,
    });
    if default {
        // `BrandConfig.default`: a new, empty config
        return Ok(call.json(json!({ "brand_config": empty_config })));
    }
    // `BrandConfig.md5_for` removes Ruby 3.4's spaces around hash arrows
    // from each attribute, including any inside a quoted string.
    let mut digest = variables.ruby_to_s().replace(" => ", "=>");
    digest.push_str(parent_md5.unwrap_or_default());
    for value in overrides.iter().flatten() {
        digest.push_str(&value.replace(" => ", "=>"));
    }
    let md5 = crate::file_store::md5_hex(digest.as_bytes());
    if let Some(existing) = bdb::config_json(pool, &md5).await? {
        return Ok(call.json(json!({ "brand_config": config_json(&existing)? })));
    }
    let mut json_cfg = empty_config.clone();
    json_cfg["md5"] = json!(md5);
    json_cfg["variables"] = variables.to_json();
    json_cfg["parent_md5"] = json!(parent_md5);
    for (k, o) in OVERRIDES.iter().zip(&overrides) {
        json_cfg[*k] = json!(o);
    }
    let yaml_vars = (!variables.blank()).then(|| yaml::encode(&indifferent_yaml(&variables)));
    let shard = canvas_db::default_shard_id(pool).await?;
    let now = call.ctx.clock.now_naive();
    let mut conn = pool.acquire().await.map_err(Fallback::after_write)?;
    bdb::insert_config(&mut conn, &md5, yaml_vars.as_deref(), parent_md5, &overrides, now).await.map_err(Fallback::after_write)?;
    let id = bdb::create_progress(&mut conn, me, "User", me, "brand_config_save_and_sync_to_s3", None, now)
        .await
        .map_err(Fallback::after_write)?;
    let progress = progress_row(&mut conn, id).await.map_err(crate::api::Fallback::after_write)?;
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
    canvas_jobs::progress::find(conn, id).await.map_err(Fallback::after_write)?.ok_or_else(|| Fallback::after_write("progress row disappeared"))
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
    let (account, me) = match call_gate(&call, &raw, !matches!(action, Action::Destroy)).await? {
        Ok(g) => g,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    crate::after_write::note_error_at(ErrorAt::new("Account", account.id, Some("brand_configs")));
    let (mut session, before) = load_session(&call).await?;
    let old = session.delete("brand_config");
    let old_md5 = match &old {
        None | Some(SessionVal::Nil) => None,
        Some(h @ SessionVal::Hash(..)) => match sym_get(h, "md5") {
            Some(SessionVal::Nil) | None => None,
            Some(SessionVal::Int(n)) => Some(n.to_string()),
            Some(SessionVal::Bool(b)) => Some(b.to_string()),
            Some(SessionVal::Symbol(s)) => Some(s.clone()),
            Some(v) => v.as_str(),
        },
        Some(SessionVal::Str(..) | SessionVal::Array(_) | SessionVal::Int(_)) => {
            return Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into()));
        }
        Some(SessionVal::Symbol(_)) => return Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into())),
        Some(value) => {
            let receiver = match value {
                SessionVal::Bool(true) => "true",
                SessionVal::Bool(false) => "false",
                _ => "an instance of Time",
            };
            return Err(Fallback::raised("NoMethodError", format!("undefined method '[]' for {receiver}")));
        }
    };
    let old_type = old.as_ref().and_then(|h| sym_get(h, "type")).cloned();
    match action {
        Action::Destroy => {
            english(&call, lang.as_deref()).await?;
            session.flash_keep_set("notice", "Theme editor changes have been cancelled.");
            if let Some(md5) = &old_md5 {
                bdb::destroy_if_unused(pool, md5).await?;
            }
            redirect(&call, session, before, &format!("{}/accounts/{}/brand_configs", call.origin, account.id)).map_err(Fallback::after_write)
        }
        // write-safety-reset: the writes above are in the other arms
        Action::SaveToUserSession => {
            let new = match call.params.value("brand_config_md5") {
                Some(Param::Str(s)) if s.is_empty() => {
                    let parent = parent_config(&call.ctx, account.id).await?;
                    Some((parent.and_then(|p| p["md5"].as_str().map(str::to_owned)), "default"))
                }
                None | Some(Param::Null | Param::Bool(false)) => None,
                Some(param) => {
                    let ids = match param {
                        Param::List(ids) => ids.as_slice(),
                        id => std::slice::from_ref(id),
                    };
                    for id in ids {
                        if matches!(id, Param::Hash(_)) {
                            return Err(Fallback::raised("TypeError", "can't quote ActionController::Parameters".into()));
                        }
                        if bdb::config_json(pool, &id.ruby_to_s()).await?.is_none() {
                            return Err(Fallback::not_found_at(ErrorAt::new("Account", account.id, Some("brand_configs"))));
                        }
                    }
                    if matches!(param, Param::List(_)) {
                        return Err(Fallback::no_method_on("md5", param));
                    }
                    Some((Some(param.ruby_to_s()), "base"))
                }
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
            // a stored flash rides along: `redirect_to` keeps it, and the
            // kept flash stores as it was written (`discard` empty)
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
                return Err(Fallback::not_found_at(ErrorAt::new("Account", account.id, Some("brand_configs"))));
            }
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
                bdb::destroy_if_unused(pool, md5).await.map_err(Fallback::after_write)?;
            }
            let body = json!({ "subAccountProgresses": [progress_json(&progress, &call.origin)] });
            let mut res = call.json(body);
            write_session(&call, &mut res, session, before);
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
async fn load_session(call: &Call) -> Result<(SessionHash, Entries), Fallback> {
    // a cookie the store rejects (expired or unreadable) loads as an
    // empty session, with the request's fresh id, as in Rails
    let had_cookie = call.ctx.session.is_some();
    let mut session = SessionHash::from_ctx(&call.ctx);
    let before = had_cookie.then(|| session.entries.clone());
    if let Some(login) = &call.ctx.login {
        let shard = canvas_db::default_shard_id(call.ctx.app.db.default_pool()).await?;
        session.set_i64("user_id", shard * IDS_PER_SHARD + login.user.id);
    }
    Ok((session, before))
}

/// The session cookie (when changed) and `_csrf_token`; the
/// `request_context` layer sends `log_session_id`.
fn write_session(call: &Call, res: &mut Response, mut session: SessionHash, before: Entries) {
    let key = &call.ctx.app.cookie_key;
    let now = call.ctx.clock.now().timestamp();
    let h = res.headers_mut();
    if before.as_ref() != Some(&session.entries) {
        h.append(header::SET_COOKIE, session.to_set_cookie(key, now));
    }
    let masked = crate::session::masked_csrf_token(&call.ctx.csrf.token);
    h.append(header::SET_COOKIE, HeaderValue::from_str(&crate::session::csrf_set_cookie(&masked)).expect("url-encoded token"));
}

fn redirect(call: &Call, session: SessionHash, before: Entries, to: &str) -> Outcome {
    // an action's redirect: `cache_buster` runs
    let mut res = crate::routes::modules::redirect_302(to, true)?;
    write_session(call, &mut res, session, before);
    Ok(page::frame_ancestors(res, &crate::routes::modules::default_host(&call.ctx).unwrap_or_default()))
}
