//! `PluginsController`: `index`, `show`, `update` (HTML & JSON) and `/api/v1/plugins/:id`.

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::public_feeds_rows as db;
use serde_json::{Map, Value, json};

use super::plugins_registry::{PLUGINS, PluginMeta, find_plugin};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Param};
use crate::page::{self, AccountShell, Crumb, Page, Req, Shell};
use crate::routes::auth::session_cookie::flash_redirect;

fn wants_json(req: &Request, raw_id: Option<&str>) -> bool {
    if raw_id.is_some_and(|s| s.ends_with(".json")) || req.uri().path().ends_with(".json") {
        return true;
    }
    crate::api::format::negotiated_accept(req.headers())
        .is_some_and(|a| a.starts_with("application/json") || a.starts_with("text/json"))
}

fn strip_json(raw: &str) -> &str {
    raw.strip_suffix(".json").unwrap_or(raw)
}

fn is_xhr(req: &Request) -> bool {
    req.headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"))
}

pub(in crate::routes) fn permission_denied_redirect(ctx: &crate::ctx::Ctx, base_url: &str, locale: &str) -> Result<Response, Fallback> {
    let msg = crate::i18n::t(
        locale,
        "application.errors.permission_denied",
        "You don't have permission to access that page",
        &[],
    );
    flash_redirect(ctx, &format!("{base_url}/"), "error", &msg, false)
}


fn plugin_doesnt_exist_redirect(
    ctx: &crate::ctx::Ctx,
    base_url: &str,
    locale: &str,
    flash_key: &str,
    id: &str,
    default_host: &str,
) -> Result<Response, Fallback> {
    let msg = crate::i18n::t(
        locale,
        "plugins.errors.plugin_doesnt_exist",
        "The plugin %{id} doesn't exist.",
        &[("id", id)],
    );
    let res = flash_redirect(ctx, &format!("{base_url}/plugins"), flash_key, &msg, false)?;
    Ok(crate::page::frame_ancestors(
        crate::routes::auth::login_redirect::no_cache(res),
        default_host,
    ))
}

fn fix_site_admin_crumb(req: &Req, page: &mut Page, locale: &str) {
    for c in &mut page.crumbs {
        if c.url.as_deref() == Some("/accounts/site_admin") {
            c.name = crate::i18n::t(locale, "crumbs.site_admin", "Site Admin", &[]);
            c.url = Some(format!("{}/accounts/site_admin", req.base_url()));
        }
    }
}

/// `GET /plugins` (`plugins#index`).
pub(crate) async fn index(State(app): State<AppState>, req: Request) -> Response {
    page::serve(app, req, index_page).await
}

async fn index_page(mut req: Req) -> Result<Response, Fallback> {
    if req.ctx.login.as_ref().is_none_or(|l| l.pseudonym.is_none()) {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let ctx = AccountShell::load_site_admin(&req, &shell, &["manage_site_settings"]).await?;
    let l = shell.locale.as_str();
    if !ctx.can("manage_site_settings") {
        return permission_denied_redirect(&req.ctx, &req.base_url(), l);
    }
    let esc = crate::page::nav::esc;
    let page_title = crate::i18n::t(l, "plugins.index.page_title", "Canvas Plugins", &[]);
    let rev = crate::i18n::t(l, "canvas_revision_unknown", "Unknown", &[]);
    let th_name = esc(&crate::i18n::t(l, "plugins.index.name", "Name", &[]));
    let th_desc = esc(&crate::i18n::t(l, "plugins.index.description", "Description", &[]));
    let th_tag = esc(&crate::i18n::t(l, "plugins.index.tag", "Tag", &[]));
    let th_web = esc(&crate::i18n::t(l, "plugins.index.website", "Website", &[]));
    let th_author = esc(&crate::i18n::t(l, "plugins.index.author", "Author", &[]));
    let th_ver = esc(&crate::i18n::t(l, "plugins.index.version", "Version", &[]));

    let mut rows = String::new();
    for (idx, p) in PLUGINS.iter().enumerate() {
        let cls = if idx % 2 == 0 { "odd" } else { "even" };
        let name_cell = if p.has_partial {
            format!("              <a class=\"name\" href=\"/plugins/{}\">{}</a>", esc(p.id), esc(p.name))
        } else {
            format!("              <span class=\"name\">{}</span>", esc(p.name))
        };
        let desc_cell = if p.description.trim().is_empty() {
            String::new()
        } else {
            format!("<span class=\"description\">{}</span>", esc(p.description))
        };
        let web_cell = if p.website.trim().is_empty() {
            "\n        ".to_string()
        } else {
            format!(
                "\n              <a href=\"{}\" class=\"icon-link not_external\"></a>\n        ",
                esc(p.website)
            )
        };
        let author_cell = if p.author_website.trim().is_empty() {
            esc(p.author)
        } else {
            format!("<a href=\"{}\">{}</a>", esc(p.author_website), esc(p.author))
        };
        let config_cell = if p.has_partial {
            format!(
                "<a class=\"Button Button--small icon-settings\" href=\"/plugins/{}\"></a>",
                esc(p.id)
            )
        } else {
            String::new()
        };
        rows.push_str(&format!(
            "        <tr class=\"{cls}\">\n          <td class='name' nowrap=\"nowrap\">\n{name_cell}\n          </td>\n          <td class='description'>{desc_cell}</td>\n          <td class='tag'>{tag}</td>\n          <td class='website'>{web_cell}</td>\n          <td class=\"author\">{author_cell}</td>\n          <td class=\"version\">{ver}</td>\n          <td class=\"configure\">{config_cell}</td>\n        </tr>\n",
            tag = esc(p.tag),
            ver = esc(p.version),
        ));
    }

    let content = format!(
        "\n\n\n<span class=\"small pull-right\">\n  Revision: {rev_esc}\n</span>\n\n<h2>\n  {title_esc}\n</h2>\n\n  <table class=\"ic-Table ic-Table--striped\">\n  <thead>\n      <tr>\n        <th>{th_name}</th>\n        <th>{th_desc}</th>\n        <th>{th_tag}</th>\n        <th>{th_web}</th>\n        <th>{th_author}</th>\n        <th>{th_ver}</th>\n        <th>&nbsp;</th>\n      </tr>\n    </thead>\n    <tbody>\n{rows}    </tbody>\n  </table>\n",
        rev_esc = esc(&rev),
        title_esc = esc(&page_title),
    );
    let mut page = ctx.page(Page {
        title: Some(page_title),
        crumbs: vec![Crumb::text(crate::i18n::t(l, "crumbs.plugins", "Plugins", &[]))],
        active_tab: Some("plugins".into()),
        js_env_from_view: true,
        content,
        ..Page::default()
    });
    fix_site_admin_crumb(&req, &mut page, l);
    page::render(&req, &shell, page).await
}

/// `GET /plugins/:id` (`plugins#show`, HTML or JSON).
pub(super) async fn show(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    if wants_json(&req, Some(&id)) {
        let xhr = is_xhr(&req);
        return api::serve(app, req, move |call| async move {
            let res = show_json_action(call, strip_json(&id).to_string(), false).await?;
            Ok(crate::routes::auth::login_redirect::cache_buster_after_action(xhr, res))
        })
        .await;
    }
    page::serve(app, req, move |req| show_page(req, id, Vec::new())).await
}

/// `GET /api/v1/plugins/:id` (`plugins#show` API).
pub(crate) async fn api_show(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| show_json_action(call, strip_json(&id).to_string(), true)).await
}

/// `PUT/PATCH /plugins/:id` (`plugins#update`, HTML or JSON).
pub(super) async fn update(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    let json_req = wants_json(&req, Some(&id));
    let xhr = is_xhr(&req);
    let default_host = req
        .headers()
        .get("x-canvas-test-host")
        .and_then(|v| v.to_str().ok())
        .filter(|_| app.test_mode)
        .unwrap_or("localhost")
        .to_string();
    let (parts, body) = req.into_parts();
    api::serve_json(app, Request::from_parts(parts.clone(), body), move |call| {
        update_action(call, strip_json(&id).to_string(), json_req, false, xhr, default_host, Some(parts))
    })
    .await
}

/// `PUT /api/v1/plugins/:id` (`plugins#update` API).
pub(crate) async fn api_update(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| {
        update_action(call, strip_json(&id).to_string(), true, true, false, "localhost".to_string(), None)
    })
    .await
}

fn default_settings_value(plugin: &PluginMeta) -> Value {
    match plugin.default_settings_json {
        Some(raw) => serde_json::from_str(raw).unwrap_or(Value::Null),
        None => Value::Null,
    }
}

fn json_to_yaml(v: &Value) -> Yaml {
    match v {
        Value::Null => Yaml::Nil,
        Value::Bool(b) => Yaml::Bool(*b),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Yaml::Int(i)
            } else if let Some(f) = n.as_f64() {
                Yaml::Float(f)
            } else {
                Yaml::Str(n.to_string())
            }
        }
        Value::String(s) => Yaml::Str(s.clone()),
        Value::Array(arr) => Yaml::Array(arr.iter().map(json_to_yaml).collect()),
        Value::Object(map) => Yaml::Hash(
            map.iter()
                .map(|(k, v)| (Yaml::Str(k.clone()), json_to_yaml(v)))
                .collect(),
        ),
    }
}

fn param_to_yaml_trimmed(p: &Param) -> Yaml {
    match p {
        Param::Null => Yaml::Nil,
        Param::Bool(b) => Yaml::Bool(*b),
        Param::Num(s) => Yaml::Str(s.trim().to_string()),
        Param::Str(s) => Yaml::Str(s.trim().to_string()),
        Param::List(list) => Yaml::Array(list.iter().map(param_to_yaml_trimmed).collect()),
        Param::Hash(map) => Yaml::HashWithIndifferentAccess(
            map.iter()
                .map(|(k, v)| (Yaml::Str(k.clone()), param_to_yaml_trimmed(v)))
                .collect(),
        ),
    }
}

fn yaml_param(value: &Yaml) -> Result<Param, Fallback> {
    let params = api::Params::from_query("").with_json(Map::from_iter([
        ("settings".into(), crate::api::raised::yaml_as_json(value)?)
    ]));
    Ok(params.value("settings").cloned().unwrap_or(Param::Null))
}

fn posted_settings(params: &api::Params) -> Result<super::plugin_validators::Fields, Fallback> {
    match params.value("settings") {
        None | Some(Param::Null) => Ok(Default::default()),
        Some(Param::Hash(fields)) => Ok(fields.clone()),
        Some(value) => Err(Fallback::no_method_on("to_unsafe_h", value)),
    }
}

fn yaml_to_string_entries(v: Yaml) -> Result<Vec<(Yaml, Yaml)>, Fallback> {
    match v {
        Yaml::Nil => Ok(Vec::new()),
        Yaml::Hash(entries) | Yaml::HashWithIndifferentAccess(entries) => Ok(entries
            .into_iter()
            .map(|(k, v)| {
                let ks = match k {
                    Yaml::Symbol(s) | Yaml::Str(s) => Yaml::Str(s),
                    other => other,
                };
                (ks, v)
            })
            .collect()),
        other => Err(Fallback::no_method_on("with_indifferent_access", &yaml_param(&other)?)),
    }
}

async fn show_json_action(call: Call, id: String, is_api: bool) -> Result<Response, Fallback> {
    if !is_api && call.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    if let Some(res) = crate::routes::sis_jobs::require_site_admin_permission(&call, "manage_site_settings").await? {
        return Ok(res);
    }
    let Some(plugin) = find_plugin(&id) else {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "message": format!("The plugin {id} doesn't exist") }),
        )));
    };
    let pool = call.ctx.app.db.default_pool();
    let row = db::plugin_setting_full(pool, plugin.id).await?;
    let (mut settings, created_at, updated_at, disabled) = match row {
        Some(r) => {
            let s = match r.settings.as_deref().filter(|s| !s.trim().is_empty()) {
                None => Value::Null,
                Some(raw) => {
                    let y = crate::api::raised::yaml(raw)?;
                    crate::api::raised::yaml_json(&y)?
                }
            };
            (
                s,
                crate::routes::sis_jobs::iso8601_opt(r.created_at),
                crate::routes::sis_jobs::iso8601_opt(r.updated_at),
                r.disabled.unwrap_or(false),
            )
        }
        None => {
            let mut s = default_settings_value(plugin);
            if let Value::Object(ref mut m) = s {
                for &enc in plugin.encrypted {
                    m.insert(enc.to_string(), Value::String(String::new()));
                }
            }
            (s, Value::Null, Value::Null, true)
        }
    };
    // `lib/api/v1/plugin.rb:33`: `hash["settings"]&.delete_if { |k, _| k.start_with?(*plugin.encrypted_settings) }`
    // Every registered `encrypted_settings` array in Canvas holds Ruby Symbols, so
    // `String#start_with?(:sym)` raises TypeError whenever `settings` has any key.
    if !plugin.encrypted.is_empty() {
        if let Value::Object(ref m) = settings {
            if !m.is_empty() {
                return Err(Fallback::raised(
                    "TypeError",
                    "no implicit conversion of Symbol into String".into(),
                ));
            }
        }
    }
    let _ = &mut settings;
    let mut out = Map::new();
    out.insert("settings".into(), settings);
    out.insert("created_at".into(), created_at);
    out.insert("updated_at".into(), updated_at);
    out.insert("id".into(), Value::String(plugin.id.to_string()));
    out.insert("plugin_setting".into(), json!({ "disabled": disabled }));
    Ok(call.json(Value::Object(out)))
}

async fn update_action(
    call: Call,
    id: String,
    json_req: bool,
    is_api: bool,
    xhr: bool,
    default_host: String,
    parts: Option<axum::http::request::Parts>,
) -> Result<Response, Fallback> {
    if call.ctx.login.as_ref().is_none_or(|l| l.pseudonym.is_none()) {
        return if is_api {
            Ok(call.error(ApiError::Unauthenticated))
        } else {
            Err(Fallback::LOGIN_REQUIRED)
        };
    }
    if json_req || is_api {
        if let Some(res) = crate::routes::sis_jobs::require_site_admin_permission(&call, "manage_site_settings").await? {
            return Ok(res);
        }
    } else {
        let can = crate::routes::sis_jobs::require_site_admin_permission(&call, "manage_site_settings")
            .await?
            .is_none();
        if !can {
            return permission_denied_redirect(&call.ctx, &call.origin, "en");
        }
    }

    let Some(plugin) = find_plugin(&id) else {
        return if json_req || is_api {
            Ok(crate::routes::auth::login_redirect::cache_buster_after_action(
                xhr,
                call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "message": "The plugin doesn't exist" }),
                )),
            ))
        } else {
            plugin_doesnt_exist_redirect(&call.ctx, &call.origin, "en", "error", &id, &default_host)
        };
    };

    let pool = call.ctx.app.db.default_pool();
    let site_admin = crate::site_admin::id(&call.ctx).await?;
    crate::after_write::note_context("Account", site_admin);
    crate::after_write::note_error_at(crate::page::error_pages::ErrorAt::new("Account", site_admin, Some("plugins")));
    let existing = db::plugin_setting_full(pool, plugin.id).await?;
    let cur_disabled = existing.as_ref().and_then(|r| r.disabled).unwrap_or(true);
    let new_disabled = match call.params.value("plugin_setting") {
        Some(Param::Hash(ps)) => match ps.get("disabled") {
            Some(Param::Null) | None => cur_disabled,
            Some(v) => crate::routes::accounts::param_to_bool(Some(v))?,
        },
        Some(Param::Str(_) | Param::List(_)) => return Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into())),
        Some(Param::Bool(true) | Param::Num(_)) => return Err(Fallback::no_method_on("[]", call.params.value("plugin_setting").unwrap())),
        _ => cur_disabled,
    };

    let new_settings_yaml = if !new_disabled {
        let fields = posted_settings(&call.params)?;
        let mut base = match existing.as_ref().and_then(|r| r.settings.as_deref()).filter(|s| !s.trim().is_empty()) {
            Some(raw) => yaml_to_string_entries(crate::api::raised::yaml(raw)?)?,
            None => match plugin.default_settings_json {
                Some(_) => yaml_to_string_entries(json_to_yaml(&default_settings_value(plugin)))?,
                None => Vec::new(),
            },
        };
        let fields = if plugin.has_validator {
            let secret_present = base.iter().any(|(k, v)| matches!(k, Yaml::Str(s) if s == "secret_enc" || s == "secret")
                && yaml_scalar_str(Some(v)).is_some_and(|s| !s.is_empty()));
            match super::plugin_validators::validate(&call, plugin, fields, secret_present).await? {
                Ok(fields) => fields,
                Err(errors) => {
                    if !json_req && let Some(parts) = parts {
                        let mut req = Req::from_parts(call.ctx, &parts);
                        req.params = call.params;
                        return Box::pin(show_page(req, id, errors)).await;
                    }
                    let res = call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({"message":"error saving plugin"})));
                    return Ok(if is_api { res } else { crate::routes::auth::login_redirect::cache_buster_after_action(xhr, res) });
                }
            }
        } else {
            fields
        };
        for (k, v) in fields {
            let yv = if matches!(v, Param::Num(_)) { json_to_yaml(&v.to_json()) } else { param_to_yaml_trimmed(&v) };
            set_key(&mut base, k, yv);
        }
        for &key in plugin.encrypted {
            let Some(pos) = base.iter().position(|(k, _)| matches!(k, Yaml::Str(s) if s == key)) else { continue };
            let Some(value) = yaml_scalar_str(Some(&base[pos].1)).filter(|s| !s.trim().is_empty()) else { continue };
            base.remove(pos);
            base.retain(|(k, _)| !matches!(k, Yaml::Str(s) if s == &format!("{key}_dec")));
            if value != DUMMY {
                let encryption_key = call.ctx.app.encryption_keys.first().map(String::as_str).unwrap_or("");
                let (encrypted, salt) = crate::routes::auth::crypto::encrypt_canvas_password(&value, "instructure_plugin_setting", encryption_key);
                set_key(&mut base, format!("{key}_enc"), Yaml::Str(encrypted));
                set_key(&mut base, format!("{key}_salt"), Yaml::Str(salt));
            }
        }
        Some(yaml::encode(&Yaml::HashWithIndifferentAccess(base)))
    } else if let Some(ref row) = existing {
        row.settings.clone()
    } else {
        plugin
            .default_settings_json
            .map(|_| yaml::encode(&json_to_yaml(&default_settings_value(plugin))))
    };

    let changed = match &existing {
        None => true,
        Some(row) => row.disabled != Some(new_disabled) || row.settings != new_settings_yaml,
    };
    if changed {
        let now = call.ctx.clock.now_naive();
        db::upsert_plugin_setting(
            pool,
            existing.as_ref().map(|r| r.id),
            plugin.id,
            new_settings_yaml.as_deref(),
            new_disabled,
            now,
        )
        .await?;
    }

    if json_req || is_api {
        let res = call.json(json!({ "message": "Plugin settings successfully updated." }));
        Ok(if is_api {
            res
        } else {
            crate::routes::auth::login_redirect::cache_buster_after_action(xhr, res)
        })
    } else {
        let res = flash_redirect(
            &call.ctx,
            &format!("{}/plugins/{}", call.origin, plugin.id),
            "notice",
            "Plugin settings successfully updated.",
            false,
        )?;
        Ok(crate::page::frame_ancestors(
            crate::routes::auth::login_redirect::cache_buster_after_action(xhr, res),
            &default_host,
        ))
    }
}

const DUMMY: &str = "~!?3NCRYPT3D?!~";

fn set_key(entries: &mut Vec<(Yaml, Yaml)>, key: String, value: Yaml) {
    if let Some((_, slot)) = entries.iter_mut().find(|(k, _)| matches!(k, Yaml::Str(s) | Yaml::Symbol(s) if s == &key)) {
        *slot = value;
    } else {
        entries.push((Yaml::Str(key), value));
    }
}

fn canvadocs_lookup<'a>(entries: &'a [(Yaml, Yaml)], indifferent: bool, key: &str) -> Option<&'a Yaml> {
    entries.iter().find_map(|(k, v)| match k {
        Yaml::Symbol(s) if s == key => Some(v),
        Yaml::Str(s) if indifferent && s == key => Some(v),
        _ => None,
    })
}

fn yaml_scalar_str(v: Option<&Yaml>) -> Option<String> {
    match v? {
        Yaml::Nil => None,
        Yaml::Str(s) => Some(s.clone()),
        Yaml::Symbol(s) => Some(s.clone()),
        Yaml::Int(n) => Some(n.to_string()),
        Yaml::Float(f) => Some(crate::throttle::ruby_float(*f)),
        Yaml::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn yaml_truthy(v: Option<&Yaml>) -> bool {
    match v {
        None | Some(Yaml::Nil) => false,
        Some(Yaml::Bool(b)) => *b,
        Some(Yaml::Int(n)) => *n != 0,
        Some(Yaml::Str(s)) => matches!(
            s.trim().to_ascii_lowercase().as_str(),
            "true" | "t" | "1" | "y" | "yes" | "on"
        ),
        _ => false,
    }
}

async fn show_page(mut req: Req, id: String, errors: Vec<String>) -> Result<Response, Fallback> {
    if req.ctx.login.as_ref().is_none_or(|l| l.pseudonym.is_none()) {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    let (id, ext) = id.split_once('.').unwrap_or((&id, ""));
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let ctx = AccountShell::load_site_admin(&req, &shell, &["manage_site_settings"]).await?;
    let l = shell.locale.as_str();
    if !ctx.can("manage_site_settings") {
        return permission_denied_redirect(&req.ctx, &req.base_url(), l);
    }
    let at = crate::page::error_pages::ErrorAt::new("Account", ctx.account.id, Some("plugins"));
    crate::after_write::note_context("Account", ctx.account.id);
    crate::after_write::note_error_at(at);
    if (!req.html_format && errors.is_empty() && ext != "html") || !matches!(ext, "" | "html") {
        return Err(Fallback::unknown_format_at(at));
    }
    let Some(plugin) = find_plugin(id) else {
        return plugin_doesnt_exist_redirect(&req.ctx, &req.base_url(), l, "notice", &id, &shell.default_host);
    };
    if matches!(plugin.id, "adobe_connect" | "cisco_webex") {
        // show.html.erb registers its JavaScript before rendering the partial.
        crate::after_write::note_page(Page { js_bundles: vec!["plugins"], ..Default::default() });
        let message = "Do not use OpenObject except for testing backwards compatibility with prior OpenObject usage";
        return Err(Fallback::raised("ActionView::Template::Error", format!("{message} caused by {message}")));
    }
    if !plugin.has_partial {
        return Err(Fallback::raised("Psych::DisallowedClass", "Tried to dump unspecified class: Module".into()));
    }
    let pool = req.ctx.app.db.default_pool();
    let row = db::plugin_setting_row(pool, plugin.id).await?;
    let (form_attrs, disabled, settings_raw) = match row {
        Some((ps_id, settings, disabled)) => (
            format!("class=\"edit_plugin_setting\" id=\"edit_plugin_setting_{ps_id}\""),
            disabled == Some(true),
            settings,
        ),
        None => (
            "class=\"new_plugin_setting\" id=\"new_plugin_setting\"".to_string(),
            true,
            None,
        ),
    };
    let posted = posted_settings(&req.params)?;
    let (mut entries, indifferent) = match settings_raw.as_deref().filter(|s| !s.trim().is_empty()) {
        None => (yaml_to_string_entries(json_to_yaml(&default_settings_value(plugin)))?, true),
        Some(raw) => match crate::api::raised::yaml(raw)? {
            Yaml::Hash(e) => (e, false),
            Yaml::HashWithIndifferentAccess(e) => (e, true),
            Yaml::Nil => (Vec::new(), false),
            other => return Err(Fallback::no_method_on("merge", &yaml_param(&other)?)),
        },
    };
    for &key in plugin.encrypted {
        if entries.iter().any(|(k, _)| matches!(k, Yaml::Str(s) | Yaml::Symbol(s) if s == &format!("{key}_enc"))) {
            set_key(&mut entries, key.into(), Yaml::Str(DUMMY.into()));
        }
    }
    for (key, val) in posted { set_key(&mut entries, key, json_to_yaml(&val.to_json())); }
    let esc = crate::page::nav::esc;
    let api_key_val = yaml_scalar_str(canvadocs_lookup(&entries, indifferent, "api_key"))
        .map_or(String::new(), |v| format!("value=\"{}\" ", esc(&v)));
    let base_url_val = yaml_scalar_str(canvadocs_lookup(&entries, indifferent, "base_url"))
        .map_or(String::new(), |v| format!("value=\"{}\" ", esc(&v)));
    let annot_checked = if yaml_truthy(canvadocs_lookup(&entries, indifferent, "annotations_supported")) {
        "checked=\"checked\" "
    } else {
        ""
    };
    let heading = crate::i18n::join_title(
        l,
        &[&crate::i18n::t(l, "plugins.show.page_title", "Plugin Settings", &[]), plugin.name],
    );
    let disable_label = esc(&crate::i18n::t(l, "plugins.show.labels.disabled", "Disable this Plugin", &[]));
    let desc = esc(&crate::i18n::t(
        l,
        "plugins.canvadocs_settings.description",
        "This plugin integrates with Canvadocs (or any\n        Box View compatible API) to provide an HTML5 document previewer.",
        &[],
    ));
    let api_key_label = esc(&crate::i18n::before_label(
        l,
        &crate::i18n::t(l, "plugins.canvadocs_settings.labels.api_key", "API Key", &[]),
    ));
    let base_url_label = esc(&crate::i18n::before_label(
        l,
        &crate::i18n::t(l, "plugins.canvadocs_settings.labels.base_url", "Base URL", &[]),
    ));
    let annot_label = esc(&crate::i18n::before_label(
        l,
        &crate::i18n::t(l, "plugins.canvadocs_settings.labels.annotations_supported", "Annotations Supported", &[]),
    ));
    let apply_btn = esc(&crate::i18n::t(l, "buttons.apply", "Apply", &[]));
    let back_link = esc(&crate::i18n::t(
        l,
        "plugins.show.back_to_list",
        "Return to plugins list",
        &[],
    ));
    let checked = if disabled && errors.is_empty() { "checked=\"checked\" " } else { "" };
    let partial = if plugin.id == "canvadocs" {
        format!(r#"

  <table style="width: 500px;" class="formtable">
    <tr>
      <td colspan="2">
        <p>{desc}</p>
      </td>
    </tr>
    <tr>
      <td><label for="settings_api_key">{api_key_label}</label></td>
      <td><input {api_key_val}type="text" name="settings[api_key]" id="settings_api_key" /></td>
    </tr>
    <tr>
      <td><label for="settings_base_url">{base_url_label}</label></td>
      <td><input {base_url_val}type="text" name="settings[base_url]" id="settings_base_url" /></td>
    </tr>
    <tr>
      <td><label for="settings_annotations_supported">{annot_label}</label></td>
      <td><input name="settings[annotations_supported]" type="hidden" value="0" autocomplete="off" /><input type="checkbox" value="1" {annot_checked}name="settings[annotations_supported]" id="settings_annotations_supported" /></td>
    </tr>
  </table>
"#)
    } else {
        plugin_form(plugin.id, &req.base_url(), &entries)?
    };
    let mut explanation = String::new();
    if !errors.is_empty() {
        let n = errors.len();
        let noun = if n == 1 { "error" } else { "errors" };
        explanation = format!("      <div id=\"error_explanation\">\n        <h2>{n} {noun} prohibited this plugin from being saved:</h2>\n\n        <ul>\n");
        for error in &errors { explanation.push_str(&format!("          <li>{}</li>\n", esc(error))); }
        explanation.push_str("        </ul>\n      </div>");
    }
    let content = format!(
        r##"

<h2>{h_esc}</h2>



<div id="settings">
  <form {form_attrs} action="/plugins/{id}" accept-charset="UTF-8" method="post"><input name="utf8" type="hidden" value="&#x2713;" autocomplete="off" /><input type="hidden" name="_method" value="put" autocomplete="off" />
    <div style="margin-bottom: 15px; margin-top: -10px;">
      <input name="plugin_setting[disabled]" type="hidden" value="0" autocomplete="off" /><input class="disabled_checkbox" type="checkbox" value="1" {checked}name="plugin_setting[disabled]" id="plugin_setting_disabled" />
      <label for="plugin_setting_disabled">{disable_label}</label>
    </div>

{explanation}
    <div class="box tabular plugin_settings">
      {partial}
    </div>
    <div class='button-container'>
      <button type="submit" class="btn save_button">{apply_btn}</button>
      <a class="btn btn button-secondary" href="/plugins">{back_link}</a>
    </div>
</form></div>

<p></p>
"##,
        h_esc = esc(&heading),
    );
    let mut page = ctx.page(Page {
        title: Some(heading),
        js_bundles: vec!["plugins"],
        crumbs: vec![
            Crumb::link(crate::i18n::t(l, "crumbs.plugins", "Plugins", &[]), "/plugins"),
            Crumb::text(plugin.name),
        ],
        active_tab: Some("plugins".into()),
        js_env_from_view: true,
        content,
        ..Page::default()
    });
    if !errors.is_empty() {
        page.flash_now.push(("error", "There was an error saving the plugin settings.".into()));
    }
    fix_site_admin_crumb(&req, &mut page, l);
    page::render(&req, &shell, page).await
}

/// Form controls from the plugin settings partials. Escape only the supplied
/// values, using the same entity spelling as Rails' form helpers.
fn plugin_form(id: &str, base_url: &str, entries: &[(Yaml, Yaml)]) -> Result<String, Fallback> {
    let source = match id {
        "academic_benchmark_importer" => include_str!("plugin_forms/academic_benchmark_importer.html"),
        "account_reports" => include_str!("plugin_forms/account_reports.html"),
        "app_center" => include_str!("plugin_forms/app_center.html"),
        "assignment_freezer" => include_str!("plugin_forms/assignment_freezer.html"),
        "big_blue_button" => include_str!("plugin_forms/big_blue_button.html"),
        "big_blue_button_fallback" => include_str!("plugin_forms/big_blue_button_fallback.html"),
        "canvas_ticketing_by_email" => include_str!("plugin_forms/canvas_ticketing_by_email.html"),
        "canvas_ticketing_by_web_post" => include_str!("plugin_forms/canvas_ticketing_by_web_post.html"),
        "clever" => include_str!("plugin_forms/clever.html"),
        "diigo" => include_str!("plugin_forms/diigo.html"),
        "etherpad" => include_str!("plugin_forms/etherpad.html"),
        "facebook" => include_str!("plugin_forms/facebook.html"),
        "github" => include_str!("plugin_forms/github.html"),
        "google_drive" => include_str!("plugin_forms/google_drive.html"),
        "grade_export" => include_str!("plugin_forms/grade_export.html"),
        "graphql_tuning" => include_str!("plugin_forms/graphql_tuning.html"),
        "i18n" => include_str!("plugin_forms/i18n.html"),
        "inst_fs" => include_str!("plugin_forms/inst_fs.html"),
        "kaltura" => include_str!("plugin_forms/kaltura.html"),
        "learnplatform" => include_str!("plugin_forms/learnplatform.html"),
        "linked_in" => include_str!("plugin_forms/linked_in.html"),
        "conditional_release_tuning" => include_str!("plugin_forms/conditional_release_tuning.html"),
        "mathman" => include_str!("plugin_forms/mathman.html"),
        "microsoft" => include_str!("plugin_forms/microsoft.html"),
        "pandapub" => include_str!("plugin_forms/pandapub.html"),
        "qti_converter" => include_str!("plugin_forms/qti_converter.html"),
        "respondus_soap_endpoint" => include_str!("plugin_forms/respondus_soap_endpoint.html"),
        "sis_import" => include_str!("plugin_forms/sis_import.html"),
        "sessions" => include_str!("plugin_forms/sessions.html"),
        "apple" => include_str!("plugin_forms/apple.html"),
        "ticketing_system" => include_str!("plugin_forms/ticketing_system.html"),
        "vericite" => include_str!("plugin_forms/vericite.html"),
        "wimba" => include_str!("plugin_forms/wimba.html"),
        _ => return Err(Fallback::NOT_FOUND),
    };
    fn form_value(value: &Yaml) -> Value {
        match value {
            Yaml::Hash(items) | Yaml::HashWithIndifferentAccess(items) => {
                Value::Object(items.iter().filter_map(|(k, v)| Some((yaml_scalar_str(Some(k))?, form_value(v)))).collect())
            }
            _ => yaml_scalar_str(Some(value)).map_or(Value::Null, |v| Value::String(crate::page::nav::esc(&v))),
        }
    }
    let settings = form_value(&Yaml::Hash(entries.to_vec()));
    let mut env = minijinja::Environment::new();
    env.set_keep_trailing_newline(true);
    env.render_str(source, minijinja::context! { settings => settings, base_url => crate::page::nav::esc(base_url) })
        .map_err(|e| Fallback::template_error("plugins/show", &e))
}
