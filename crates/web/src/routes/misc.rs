//! Small controllers no route group owns: `LegalInformationController`,
//! `EquationImagesController` and `DiscoveryPagesApiController#show`.

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};

use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Param};
use crate::page::{self, AccountShell, CourseShell, Crumb, Owner, Page, Req, Shell};
use crate::routes::auth::login_redirect::cache_buster;
use crate::routes::ported;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/terms_of_use", ported(get(terms_of_use)))
        .route("/privacy_policy", ported(get(privacy_policy)))
        .route("/equation_images/{*id}", ported(get(equation_image)))
        .route("/api/v1/discovery_pages", ported(get(discovery_page).put(discovery_page_upsert)))
        .route("/api/v1/discovery_pages/token", ported(post(discovery_page_token)))
        .route("/api/v1/immersive_reader/authenticate", ported(get(immersive_reader_authenticate)))
        .route("/external_content/retrieve/oembed", ported(get(oembed_retrieve)))
        .route("/block_editors/{id}", ported(get(block_editor_show)))
        .route("/accounts/{account_id}/analytics_hub", ported(get(analytics_hub_show)))
        .route("/courses/{course_id}/item_banks", ported(get(item_banks_show)))
        .route("/courses/{course_id}/item_banks/{*path}", ported(get(item_banks_show_sub)))
        .route("/career", ported(get(career_show_root)))
        .route("/career/accounts/{account_id}", ported(get(career_show_account)))
        .route("/career/accounts/{account_id}/{*path}", ported(get(career_show_account_sub)))
        .route("/career/courses/{course_id}", ported(get(career_show_course)))
        .route("/career/courses/{course_id}/{*path}", ported(get(career_show_course_sub)))
        .route("/career/{*path}", ported(get(career_show_path)))
        .route(
            "/api/v1/support_helpers/asset_processor/submission_details",
            ported(get(ap_submission_details)),
        )
        .route(
            "/api/v1/support_helpers/asset_processor/bulk_resubmit",
            ported(post(ap_bulk_resubmit)),
        )
        .route(
            "/api/v1/support_helpers/asset_processor_discussion/bulk_resubmit",
            ported(post(ap_bulk_resubmit_discussion)),
        )
}

fn is_xhr(req: &Request) -> bool {
    req.headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"))
}

/// `redirect_to url`: a path gets the request's origin.
fn redirect(call: &Call, url: &str) -> Response {
    if url.starts_with('/') && !url.starts_with("//") {
        crate::redirect::found(&format!("{}{url}", call.origin))
    } else {
        crate::redirect::found(url)
    }
}

/// `LegalInformationController#terms_of_use`: `Setting.get("terms_of_use_url", "/acceptable_use_policy")`.
async fn terms_of_use(State(app): State<AppState>, req: Request) -> Response {
    let xhr = is_xhr(&req);
    api::serve(app, req, move |call| async move {
        let pool = call.ctx.app.db.default_pool();
        let url = canvas_db::settings::get(pool, "terms_of_use_url").await?.unwrap_or_else(|| "/acceptable_use_policy".into());
        Ok(cache_buster(xhr, redirect(&call, &url)))
    })
    .await
}

/// `LegalInformationController#privacy_policy`.
async fn privacy_policy(State(app): State<AppState>, req: Request) -> Response {
    let xhr = is_xhr(&req);
    api::serve(app, req, move |call| async move {
        let pool = call.ctx.app.db.default_pool();
        let url = canvas_db::settings::get(pool, "privacy_policy_url")
            .await?
            .unwrap_or_else(|| "http://www.canvaslms.com/policies/privacy-policy".into());
        Ok(cache_buster(xhr, redirect(&call, &url)))
    })
    .await
}

/// `EquationImagesController#show`: a redirect to MathMan's SVG or to the
/// `equation_image_url` service.
async fn equation_image(State(app): State<AppState>, req: Request) -> Response {
    let xhr = is_xhr(&req);
    let rc = req.extensions().get::<crate::request_context::RequestContext>().cloned();
    let headers = req.headers().clone();
    // the glob segment as Rails' router gives it: the path after the prefix,
    // percent-decoded once (`+` stays)
    let raw = req.uri().path().strip_prefix("/equation_images/").unwrap_or_default().to_string();
    api::serve(app, req, move |call| async move {
        let decoded = percent_decode(&raw).ok_or(Fallback::NO_ROUTE)?;
        let latex = if percent_decode(&decoded).as_deref() == Some(decoded.as_str()) { uri_escape(&decoded) } else { decoded };
        let latex = latex.replace('+', "%2B");
        let url = match mathman_base(&call).await? {
            Some(base) => {
                let scale = call.params.get("scale").filter(|s| !s.trim().is_empty());
                let scale = scale.map(|s| format!("&scale={s}")).unwrap_or_default();
                format!("{base}svg?tex={latex}{scale}")
            }
            None => {
                let pool = call.ctx.app.db.default_pool();
                let base = canvas_db::settings::get(pool, "equation_image_url")
                    .await?
                    .unwrap_or_else(|| "http://latex.codecogs.com/svg.latex?".into());
                format!("{base}{latex}")
            }
        };
        let mut res = cache_buster(xhr, found_bytes(&url));
        if call.ctx.login.is_some() {
            ensure_web_session_cookie(&call.ctx, &headers, rc.as_ref(), &mut res).await;
        } else if !has_session_cookie(&headers) && let Some(rc) = rc {
            rc.forget_session_id();
        }
        Ok(res)
    })
    .await
}

/// [`crate::redirect::found`] for a location Ruby writes as raw bytes.
fn found_bytes(url: &str) -> Response {
    if url.is_ascii() {
        return crate::redirect::found(url);
    }
    let Ok(loc) = HeaderValue::from_bytes(url.as_bytes()) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let mut res = crate::redirect::found("/");
    res.headers_mut().insert(header::LOCATION, loc);
    res
}

/// `MathMan.use_for_svg?` and, when on, its `base_url` with a trailing `/`.
async fn mathman_base(call: &Call) -> Result<Option<String>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    // `Canvas::Plugin.find(:mathman).settings`: the row's settings when it is
    // enabled, else the defaults (`use_for_svg: false`)
    let Some((settings, disabled)) = canvas_db::settings::plugin_setting(pool, "mathman").await? else {
        return Ok(None);
    };
    if disabled == Some(true) {
        return Ok(None);
    }
    let settings = match settings.as_deref() {
        Some(s) => api::raised::yaml(s)?,
        None => return Err(Fallback::nil_method("[]")),
    };
    let on = match settings.get("use_for_svg") {
        Some(canvas_core::yaml::Value::Bool(b)) => *b,
        Some(v) => v.as_str().is_some_and(|s| matches!(s.to_ascii_lowercase().as_str(), "yes" | "true" | "on" | "1")),
        None => false,
    };
    if !on {
        return Ok(None);
    }
    let base = crate::dynamic_settings::find(Some("math-man"))
        .fetch(Some(pool), call.ctx.app.test_mode, "base_url", None)
        .await
        .map_err(crate::dynamic_settings::ConsulError::raised)?
        .ok_or_else(|| Fallback::raised("MathMan::InvalidConfigurationError", "MathMan::InvalidConfigurationError".into()))?;
    // Joining a relative path ("svg") replaces both query and fragment.
    let pre = base.split(['?', '#']).next().unwrap_or_default();
    Ok(Some(if pre.ends_with('/') { pre.to_string() } else { format!("{pre}/") }))
}

/// `URI::DEFAULT_PARSER.unescape`: `%XX` to bytes, as UTF-8. `None` when the
/// bytes aren't UTF-8 (Rails' router rejects such a path first).
fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2]))
        {
            out.push(h * 16 + l);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8(out).ok()
}

fn hex(c: u8) -> Option<u8> {
    (c as char).to_digit(16).map(|d| d as u8)
}

/// `URI::DEFAULT_PARSER.escape` (RFC 2396 `UNSAFE`): every byte outside
/// `-_.!~*'()a-zA-Z0-9;/?:@&=+$,[]` becomes `%XX`.
fn uri_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &c in s.as_bytes() {
        if c.is_ascii_alphanumeric() || b"-_.!~*'();/?:@&=+$,[]".contains(&c) {
            out.push(c as char);
        } else {
            out.push_str(&format!("%{c:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn photo_content_item_uses_the_title_as_text() {
        use serde_json::json;
        let item = convert_oembed(json!({
            "type":"photo", "title":"Image", "url":"https://example.invalid/icon.jpg", "width":80, "height":50
        })).unwrap();
        assert_eq!(item, json!({
            "text":"Image", "title":"Image", "url":"https://example.invalid/icon.jpg",
            "placementAdvice":{"displayHeight":50, "displayWidth":80, "presentationDocumentTarget":"embed"},
            "mediaType":"image/jpeg", "@type":"ContentItem", "@id":"https://example.invalid/icon.jpg"
        }));
        assert_eq!(convert_oembed(json!({"type":"link","url":"missing scheme"})), Some(json!(null)));
    }

    #[test]
    fn escapes_like_the_rfc2396_parser() {
        assert_eq!(uri_escape("x^2 + \\frac{1}{2}"), "x%5E2%20+%20%5Cfrac%7B1%7D%7B2%7D");
        assert_eq!(percent_decode("a%20b%2"), Some("a b%2".into()));
        assert_eq!(percent_decode("%5Cfrac"), Some("\\frac".into()));
    }
}

/// `Account#settings` is a serialized Hash. Only indifferent hashes
/// treat a stored string as a symbol key.
fn discovery_settings(raw: Option<&str>) -> Result<canvas_core::yaml::Value, Fallback> {
    use canvas_core::yaml::Value as Y;
    match raw.filter(|s| !s.trim().is_empty()).map(api::raised::yaml).transpose()? {
        None | Some(Y::Nil) => Ok(Y::Hash(Vec::new())),
        Some(v @ (Y::Hash(_) | Y::HashWithIndifferentAccess(_))) => Ok(v),
        _ => Err(Fallback::raised(
            "ActiveRecord::SerializationTypeMismatch",
            "Attribute was supposed to be a Hash".into(),
        )),
    }
}

/// `DiscoveryPagesApiController#show`.
async fn discovery_page(State(app): State<AppState>, req: Request) -> Response {
    use canvas_core::yaml::Value as Y;
    use serde_json::{Value, json};
    api::serve(app, req, |call| async move {
        let (root, _) = match discovery_page_auth(&call).await? {
            Ok(v) => v,
            Err(res) => return Ok(res),
        };
        let pool = call.ctx.app.db.default_pool();
        let text = canvas_db::notify_store::account_settings(pool, root).await?;
        let settings = discovery_settings(text.as_deref())?;
        let stored = match &settings {
            Y::Hash(entries) => entries.iter().find(|(k, _)| matches!(k, Y::Symbol(s) if s == "discovery_page")).map(|(_, v)| v),
            _ => settings.get("discovery_page"),
        };
        // `page[:primary] ||=` and `page[:secondary] ||=` operate on
        // symbol keys *before* the JSON conversion stringifies all keys.
        // A legacy string key and a new symbol default can share the
        // same spelling. Rails emits both in insertion order on the wire.
        let mut fields = Vec::new();
        let mut primary = false;
        let mut secondary = false;
        let mut active = false;
        if let Some(value) = stored.filter(|v| !matches!(v, Y::Nil | Y::Bool(false))) {
            let entries = value.as_hash().ok_or_else(|| Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into()))?;
            for (key, v) in entries {
                let name = api::raised::yaml_key(key)?;
                let mut item = api::raised::yaml_json_utc(v)?;
                if matches!(key, Y::Symbol(_)) || matches!(value, Y::HashWithIndifferentAccess(_)) {
                    match name.as_str() {
                        "primary" | "secondary" => {
                            primary |= name == "primary";
                            secondary |= name == "secondary";
                            if matches!(v, Y::Nil | Y::Bool(false)) {
                                item = json!([]);
                            }
                        }
                        "active" => {
                            active = true;
                            item = Value::Bool(matches!(v, Y::Bool(true)));
                        }
                        _ => {}
                    }
                }
                fields.push((name, item));
            }
        }
        if !primary {
            fields.push(("primary".into(), json!([])));
        }
        if !secondary {
            fields.push(("secondary".into(), json!([])));
        }
        if !active {
            fields.push(("active".into(), Value::Bool(false)));
        }
        let fields = fields.into_iter().map(|(key, value)| {
            let pair = call.enc.encode(json!({ (key): value }));
            pair[1..pair.len() - 1].to_owned()
        }).collect::<Vec<_>>().join(",");
        let body = format!(r#"{{"discovery_page":{{{fields}}}}}"#);
        Ok(([(header::CONTENT_TYPE, api::json::CONTENT_TYPE)], body).into_response())
    })
    .await
}

const DISCOVERY_PAGE_MAX_ITEMS: usize = 10;
const DISCOVERY_PAGE_LABEL_MAX_LEN: usize = 255;
const DISCOVERY_PAGE_ICON_VALUES: &[&str] = &[
    "apple", "auth0", "canvas", "classlink", "clever", "default",
    "facebook", "github", "google", "linkedin", "microsoft", "okta",
    "onelogin", "ping",
];

async fn discovery_page_auth(call: &Call) -> Result<Result<(i64, i64), Response>, Fallback> {
    use canvas_policy::enrollment_facts::GroupScope;
    use canvas_policy::ids::{AccountId, UserId};
    if let Some(res) = crate::routes::sis_jobs::require_user(call)? {
        return Ok(Err(res));
    }
    let root = call.ctx.domain_root_account.id;
    let me = call.ctx.user_id().expect("require_user ensured login");
    let scope = GroupScope { users: vec![UserId(me)], accounts: vec![AccountId(root)], ..Default::default() };
    let mut perm = crate::routes::courses::Perm::load(call, &scope).await?;
    let can = perm
        .ask(|p| p.grants(p.account(AccountId(root)), Some(UserId(me)), "manage_account_settings"))
        .await?;
    if !can {
        return Ok(Err(crate::routes::courses::unauthorized(call)));
    }
    Ok(Ok((root, me)))
}

struct DiscoveryEntry {
    provider_id: Option<serde_json::Value>,
    label: Option<String>,
    icon: Option<String>,
    /// Preserved key order of permitted keys (`authentication_provider_id`, `label`, `icon`).
    keys: Vec<&'static str>,
}

struct DiscoveryConfig {
    primary: Vec<DiscoveryEntry>,
    secondary: Vec<DiscoveryEntry>,
    active: bool,
    /// Order top-level keys were present before defaults (`primary`, `secondary`, `active`).
    top_keys: Vec<&'static str>,
}

fn parse_discovery_entry(p: &Param) -> Option<DiscoveryEntry> {
    let Param::Hash(map) = p else { return None };
    let mut entry = DiscoveryEntry { provider_id: None, label: None, icon: None, keys: Vec::new() };
    // Strong Parameters builds the result in filter order. That order
    // survives deep_symbolize_keys and is persisted in accounts.settings.
    for k in ["authentication_provider_id", "label", "icon"] {
        let Some(v) = map.get(k) else { continue };
        match k {
            "authentication_provider_id" => {
                let val = match v {
                    Param::Num(n) => n.parse::<i64>().map(serde_json::Value::from).unwrap_or_else(|_| serde_json::Value::String(n.clone())),
                    Param::Str(s) => serde_json::Value::String(s.clone()),
                    Param::Bool(b) => serde_json::Value::Bool(*b),
                    Param::Null => serde_json::Value::Null,
                    _ => continue,
                };
                entry.provider_id = Some(val);
                entry.keys.push("authentication_provider_id");
            }
            "label" => {
                if let Some(s) = v.text() {
                    entry.label = Some(s.to_string());
                    entry.keys.push("label");
                } else if matches!(v, Param::Null) {
                    entry.label = Some(String::new());
                    entry.keys.push("label");
                }
            }
            "icon" => {
                if let Some(s) = v.text() {
                    entry.icon = Some(s.to_string());
                    entry.keys.push("icon");
                } else if matches!(v, Param::Null) {
                    entry.keys.push("icon");
                }
            }
            _ => {}
        }
    }
    Some(entry)
}

fn parse_discovery_page_params(call: &Call) -> Result<DiscoveryConfig, Response> {
    let Some(Param::Hash(dp)) = call.params.value("discovery_page") else {
        return Err(call.error(ApiError::param_missing("discovery_page")));
    };
    let mut cfg = DiscoveryConfig {
        primary: Vec::new(),
        secondary: Vec::new(),
        active: false,
        top_keys: Vec::new(),
    };
    let parse_section = |v: &Param| -> Result<Vec<DiscoveryEntry>, Response> {
        let Param::List(items) = v else {
            return Err(call.error(ApiError::param_missing("discovery_page")));
        };
        let mut out = Vec::with_capacity(items.len());
        for item in items {
            let Some(e) = parse_discovery_entry(item) else {
                return Err(call.error(ApiError::param_missing("discovery_page")));
            };
            out.push(e);
        }
        Ok(out)
    };
    for k in ["primary", "secondary", "active"] {
        let Some(v) = dp.get(k) else { continue };
        match k {
            "primary" => {
                if !matches!(v, Param::Null) {
                    cfg.primary = parse_section(v)?;
                    cfg.top_keys.push("primary");
                }
            }
            "secondary" => {
                if !matches!(v, Param::Null) {
                    cfg.secondary = parse_section(v)?;
                    cfg.top_keys.push("secondary");
                }
            }
            "active" => {
                cfg.active = match v {
                    Param::Bool(b) => *b,
                    Param::Str(s) => matches!(s.to_ascii_lowercase().as_str(), "yes" | "true" | "on" | "1"),
                    Param::Num(n) => n == "1",
                    _ => false,
                };
                cfg.top_keys.push("active");
            }
            _ => {}
        }
    }
    for k in ["primary", "secondary", "active"] {
        if !cfg.top_keys.contains(&k) {
            cfg.top_keys.push(k);
        }
    }
    Ok(cfg)
}

fn entry_provider_id_i64(e: &DiscoveryEntry) -> i64 {
    match &e.provider_id {
        Some(serde_json::Value::Number(n)) => n.as_i64().unwrap_or(0),
        Some(serde_json::Value::String(s)) => api::paginate::ruby_to_i(s),
        _ => 0,
    }
}

fn discovery_entry_to_yaml(e: &DiscoveryEntry) -> canvas_core::yaml::Value {
    use canvas_core::yaml::Value as Y;
    let mut pairs = Vec::new();
    for &k in &e.keys {
        let v = match k {
            "authentication_provider_id" => match &e.provider_id {
                Some(serde_json::Value::Number(n)) => n.as_i64().map(Y::Int).unwrap_or(Y::Nil),
                Some(serde_json::Value::String(s)) => Y::Str(s.clone()),
                Some(serde_json::Value::Bool(b)) => Y::Bool(*b),
                _ => Y::Nil,
            },
            "label" => e.label.as_ref().map_or(Y::Nil, |s| Y::Str(s.clone())),
            "icon" => e.icon.as_ref().map_or(Y::Nil, |s| Y::Str(s.clone())),
            _ => continue,
        };
        pairs.push((Y::Symbol(k.to_owned()), v));
    }
    Y::Hash(pairs)
}

fn discovery_entry_to_json(e: &DiscoveryEntry) -> serde_json::Value {
    let mut m = serde_json::Map::new();
    for &k in &e.keys {
        let v = match k {
            "authentication_provider_id" => e.provider_id.clone().unwrap_or(serde_json::Value::Null),
            "label" => e.label.as_ref().map_or(serde_json::Value::Null, |s| serde_json::json!(s)),
            "icon" => e.icon.as_ref().map_or(serde_json::Value::Null, |s| serde_json::json!(s)),
            _ => continue,
        };
        m.insert(k.to_owned(), v);
    }
    serde_json::Value::Object(m)
}

/// `PUT /api/v1/discovery_pages` (`DiscoveryPagesApiController#upsert`).
async fn discovery_page_upsert(State(app): State<AppState>, req: Request) -> Response {
    use canvas_core::yaml::{self, Value as Y};
    use serde_json::{Map, Value, json};
    api::serve_json(app, req, |call| async move {
        let (root, _) = match discovery_page_auth(&call).await? {
            Ok(v) => v,
            Err(res) => return Ok(res),
        };
        let mut cfg = match parse_discovery_page_params(&call) {
            Ok(c) => c,
            Err(res) => return Ok(res),
        };
        let pool = call.ctx.app.db.default_pool();
        let providers = canvas_db::misc_rows::active_auth_providers(pool, root)
            .await
            .map_err(api::raised::db_err)?;
        let provider_ids: std::collections::HashSet<i64> = providers.iter().map(|p| p.id).collect();

        // Account#sanitize_discovery_page runs before validation and
        // mutates the same entries that are later serialized to YAML.
        for entry in cfg.primary.iter_mut().chain(&mut cfg.secondary) {
            if let Some(label) = &mut entry.label {
                *label = crate::user_content::sanitize_default(label)?;
            }
        }

        // `Validators::AccountSettingsValidator#validate_discovery_page`
        let mut errs: Vec<String> = Vec::new();
        let total = cfg.primary.len() + cfg.secondary.len();
        if total > DISCOVERY_PAGE_MAX_ITEMS {
            errs.push(format!(
                "discovery_page total items cannot exceed {DISCOVERY_PAGE_MAX_ITEMS} ({total} given)"
            ));
        } else {
            for (section, entries) in [("primary", &cfg.primary), ("secondary", &cfg.secondary)] {
                for (i, entry) in entries.iter().enumerate() {
                    let pid = entry_provider_id_i64(entry);
                    if !provider_ids.contains(&pid) {
                        errs.push(format!(
                            "discovery_page.{section}[{i}].authentication_provider_id is invalid or inactive"
                        ));
                        continue;
                    }
                    if entry.provider_id.is_none() || entry.provider_id == Some(Value::Null) {
                        errs.push(format!(
                            "discovery_page.{section}[{i}].authentication_provider_id is required"
                        ));
                    }
                    let label = entry.label.as_deref().unwrap_or("");
                    if label.trim().is_empty() {
                        errs.push(format!("discovery_page.{section}[{i}].label is required"));
                    } else if label.chars().count() > DISCOVERY_PAGE_LABEL_MAX_LEN {
                        errs.push(format!(
                            "discovery_page.{section}[{i}].label must be {DISCOVERY_PAGE_LABEL_MAX_LEN} characters or fewer"
                        ));
                    }
                    if let Some(icon) = entry.icon.as_deref().filter(|s| !s.trim().is_empty()) {
                        if !DISCOVERY_PAGE_ICON_VALUES.contains(&icon) {
                            errs.push(format!(
                                "discovery_page.{section}[{i}].icon must be one of: {}",
                                DISCOVERY_PAGE_ICON_VALUES.join(", ")
                            ));
                        }
                    }
                }
            }
        }
        if !errs.is_empty() {
            let errors: Vec<Value> = errs
                .into_iter()
                .map(|m| json!({ "field": "settings", "message": m, "error_code": m }))
                .collect();
            return Ok(call.error(ApiError::Json(
                StatusCode::UNPROCESSABLE_ENTITY,
                json!({ "errors": errors }),
            )));
        }

        let mut dp_yaml_entries = Vec::new();
        for &k in &cfg.top_keys {
            match k {
                "primary" => dp_yaml_entries.push((
                    Y::Symbol("primary".into()),
                    Y::Array(cfg.primary.iter().map(discovery_entry_to_yaml).collect()),
                )),
                "secondary" => dp_yaml_entries.push((
                    Y::Symbol("secondary".into()),
                    Y::Array(cfg.secondary.iter().map(discovery_entry_to_yaml).collect()),
                )),
                "active" => dp_yaml_entries.push((Y::Symbol("active".into()), Y::Bool(cfg.active))),
                _ => {}
            }
        }
        let dp_yaml = Y::Hash(dp_yaml_entries);

        let text = canvas_db::notify_store::account_settings(pool, root).await?;
        let mut settings = discovery_settings(text.as_deref())?;
        let (pairs, key) = match &mut settings {
            Y::Hash(pairs) => (pairs, Y::Symbol("discovery_page".into())),
            Y::HashWithIndifferentAccess(pairs) => (pairs, Y::Str("discovery_page".into())),
            _ => unreachable!("discovery_settings returns a hash"),
        };
        if let Some(slot) = pairs.iter_mut().find(|(k, _)| k == &key) {
            slot.1 = dp_yaml;
        } else {
            pairs.push((key, dp_yaml));
        }
        let encoded = yaml::encode(&settings);
        canvas_db::misc_rows::update_account_settings(pool, root, &encoded, call.ctx.clock.now_naive())
            .await
            .map_err(api::raised::db_err)?;

        let mut page = Map::new();
        for &k in &cfg.top_keys {
            match k {
                "primary" => {
                    page.insert("primary".into(), Value::Array(cfg.primary.iter().map(discovery_entry_to_json).collect()));
                }
                "secondary" => {
                    page.insert("secondary".into(), Value::Array(cfg.secondary.iter().map(discovery_entry_to_json).collect()));
                }
                "active" => {
                    page.insert("active".into(), Value::Bool(cfg.active));
                }
                _ => {}
            }
        }
        Ok(call.json(json!({ "discovery_page": page })))
    })
    .await
}

/// `POST /api/v1/discovery_pages/token` (`DiscoveryPagesApiController#token`).
async fn discovery_page_token(State(app): State<AppState>, req: Request) -> Response {
    use serde_json::{Map, Value, json};
    api::serve_json(app, req, |call| async move {
        let (root, me) = match discovery_page_auth(&call).await? {
            Ok(v) => v,
            Err(res) => return Ok(res),
        };
        let cfg = match parse_discovery_page_params(&call) {
            Ok(c) => c,
            Err(res) => return Ok(res),
        };
        let pool = call.ctx.app.db.default_pool();
        let providers = canvas_db::misc_rows::active_auth_providers(pool, root)
            .await
            .map_err(api::raised::db_err)?;
        let org = canvas_db::misc_rows::account_uuid(pool, root)
            .await
            .map_err(api::raised::db_err)?;
        let base = crate::session_sync::global_base(pool).await.map_err(api::raised::db_err)?;
        let build_links = |entries: &[DiscoveryEntry]| -> Result<Vec<Value>, Fallback> {
            let mut links = Vec::new();
            for entry in entries {
                let pid = entry_provider_id_i64(entry);
                let Some(prov) = providers.iter().find(|p| p.id == pid) else { continue };
                let auth_type = prov.auth_type.as_deref().unwrap_or("canvas");
                let path = if auth_type == "canvas" {
                    "/login/canvas".to_string()
                } else {
                    format!("/login/{auth_type}/{}", prov.id)
                };
                // Account#discovery_page_link_for also cleans preview labels.
                let label = crate::user_content::sanitize_default(entry.label.as_deref().unwrap_or(""))?;
                let mut m = Map::new();
                m.insert("label".into(), json!(label));
                if let Some(icon) = &entry.icon {
                    m.insert("icon".into(), json!(icon));
                }
                m.insert("path".into(), json!(path));
                links.push(Value::Object(m));
            }
            Ok(links)
        };

        let now = call.ctx.clock.now().timestamp();
        let mut payload = Map::new();
        payload.insert("iss".into(), json!("Canvas"));
        payload.insert("aud".into(), json!(["Instructure"]));
        payload.insert("exp".into(), json!(now + 30));
        payload.insert("nbf".into(), json!(now - 30));
        payload.insert("iat".into(), json!(now));
        payload.insert("jti".into(), json!(crate::page::services_jwt::random_uuid_v4()));
        payload.insert("sub".into(), json!((base + me).to_string()));
        payload.insert("org".into(), json!(org));
        payload.insert("primary".into(), Value::Array(build_links(&cfg.primary)?));
        payload.insert("secondary".into(), Value::Array(build_links(&cfg.secondary)?));
        // OSS Account#discovery_page_allowed? is false even with custom labels.
        payload.insert("customMessageDiscovery".into(), Value::Null);
        payload.insert("scope".into(), json!("discovery.preview"));

        crate::after_write::note_context("Account", root);
        let token = crate::page::services_jwt::sign_unencrypted(pool, call.ctx.app.test_mode, &Value::Object(payload)).await?;
        Ok(call.json(json!({ "token": token })))
    })
    .await
}

/// `GET /api/v1/immersive_reader/authenticate` (`ImmersiveReaderController#authenticate`).
async fn immersive_reader_authenticate(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, |call| async move {
        if let Some(res) = crate::routes::sis_jobs::require_user(&call)? {
            return Ok(res);
        }
        // In local/test/standard envs `Rails.application.credentials.immersive_reader` is absent -> 404.
        Ok(call.error(ApiError::Json(
            StatusCode::NOT_FOUND,
            serde_json::json!({ "message": "Service not found" }),
        )))
    })
    .await
}

/// True when the request carried a `_normandy_session` cookie.
pub(crate) fn has_session_cookie(headers: &axum::http::HeaderMap) -> bool {
    let prefix = format!("{}=", crate::session::COOKIE);
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .any(|pair| pair.trim().starts_with(prefix.as_str()))
}

pub(crate) fn fresh_session_id() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("OS randomness");
    let mut s = String::with_capacity(32);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(s, "{b:02x}");
    }
    s
}

/// On a non-`/api/` route authenticated without an incoming `_normandy_session`
/// cookie (e.g. `X-Canvas-Test-Pseudonym`), Rails' `load_user` writes
/// `session[:user_id] = @current_user.global_id` into a fresh session cookie.
pub(crate) async fn ensure_web_session_cookie(
    ctx: &crate::ctx::Ctx,
    req_headers: &axum::http::HeaderMap,
    rc: Option<&crate::request_context::RequestContext>,
    res: &mut Response,
) {
    let Some(login) = ctx.login.as_ref() else {
        return;
    };
    if has_session_cookie(req_headers) {
        return;
    }
    let prefix = format!("{}=", crate::session::COOKIE);
    if res
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .any(|v| v.to_str().is_ok_and(|c| c.starts_with(&prefix)))
    {
        return;
    }
    let sid = rc
        .and_then(|r| r.session_id())
        .unwrap_or_else(fresh_session_id);
    let pool = ctx.app.db.default_pool();
    let Ok(base) = crate::session_sync::global_base(pool).await else {
        return;
    };
    let uid = login.real.as_ref().map_or(login.user.id, |r| r.user.id);
    let gid = base + uid;
    let now = ctx.clock.now().timestamp();
    let entries = vec![
        (
            canvas_core::marshal::Value::Str(std::rc::Rc::new(canvas_core::marshal::RString {
                bytes: b"session_id".to_vec(),
                encoding: canvas_core::marshal::Encoding::Utf8,
            })),
            canvas_core::marshal::Value::Str(std::rc::Rc::new(canvas_core::marshal::RString {
                bytes: sid.into_bytes(),
                encoding: canvas_core::marshal::Encoding::Utf8,
            })),
        ),
        (
            canvas_core::marshal::Value::Str(std::rc::Rc::new(canvas_core::marshal::RString {
                bytes: b"user_id".to_vec(),
                encoding: canvas_core::marshal::Encoding::Utf8,
            })),
            canvas_core::marshal::Value::int(gid),
        ),
    ];
    if let Some(cookie) = crate::session::fresh(&ctx.app.cookie_key, now, entries)
        && let Ok(hv) = HeaderValue::from_str(&cookie)
    {
        res.headers_mut().append(header::SET_COOKIE, hv);
    }
}

/// `GET /external_content/retrieve/oembed` (`ExternalContentController#oembed_retrieve`).
async fn oembed_retrieve(State(app): State<AppState>, req: Request) -> Response {
    let xhr = is_xhr(&req);
    let accept = req
        .headers()
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("*/*")
        .to_string();
    let req_headers = req.headers().clone();
    let cookie = req.headers().get(header::COOKIE).and_then(|v| v.to_str().ok()).map(str::to_string);
    let rc = req.extensions().get::<crate::request_context::RequestContext>().cloned();
    let (parts, body) = req.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, 1 << 20).await else {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    crate::page::serve_error_page(app, parts, bytes, move |r| async move {
        let html = accept.contains("text/html") || accept.contains("*/*");
        if r.ctx.login.as_ref().is_none_or(|l| l.pseudonym.is_none()) {
            if xhr || !html {
                if !has_session_cookie(&req_headers)
                    && let Some(rc) = &rc
                {
                    rc.forget_session_id();
                }
                let mut res = api::Encoding::default().render(
                    StatusCode::UNAUTHORIZED,
                    serde_json::json!({ "status": "unauthenticated", "errors": [{ "message": "user authorization required" }] }),
                );
                res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
                res.headers_mut().insert(header::VARY, HeaderValue::from_static("Accept"));
                return Ok(res);
            }
            return crate::routes::auth::login_redirect::redirect_to_login(&r, cookie.as_deref());
        }
        let disabled = crate::policy_flags::enabled(
            &r.ctx,
            canvas_db::feature_flags::ContextRef::Account(r.ctx.domain_root_account.id),
            "disable_oembed_retrieve",
        )
        .await?;
        if disabled {
            let mut res = api::Encoding::default().render(
                StatusCode::GONE,
                serde_json::json!({ "message": "This endpoint is no longer supported." }),
            );
            res = cache_buster(xhr, res);
            ensure_web_session_cookie(&r.ctx, &req_headers, rc.as_ref(), &mut res).await;
            return Ok(res);
        }
        let Some(token) = r.params.get("oembed_token").filter(|s| !s.trim().is_empty()) else {
            return render_400_page_req(r, None, false).await;
        };
        let mut res = match retrieve_oembed(&r, token).await? {
            Oembed::Invalid => {
                let mut res = StatusCode::BAD_REQUEST.into_response();
                res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html"));
                res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
                res
            }
            Oembed::MissingTool => {
                return page::error_pages::render_not_found(&r, None, &req_headers, Default::default()).await;
            }
            Oembed::Denied(message) => api::Encoding::default().render(
                StatusCode::UNAUTHORIZED, serde_json::json!({ "message": message }),
            ),
            Oembed::Item(item) => cache_buster(xhr, api::Encoding::default().render(StatusCode::OK, serde_json::json!([item]))),
        };
        ensure_web_session_cookie(&r.ctx, &req_headers, rc.as_ref(), &mut res).await;
        Ok(res)
    })
    .await
}

enum Oembed {
    Invalid,
    MissingTool,
    Denied(String),
    Item(serde_json::Value),
}

/// Lti::Concerns::Oembed. Only the issuer is read before verification.
/// The URL and endpoint both come from signed claims, never query params.
async fn retrieve_oembed(req: &Req, token: &str) -> Result<Oembed, Fallback> {
    use canvas_db::lti_rows as db;
    use page::services_jwt::{self, Jose, JoseError};
    let pool = req.ctx.app.db.default_pool();
    let parts: Vec<_> = token.as_bytes().split(|&b| b == b'.').collect();
    if parts.len() != 3 {
        return Ok(Oembed::Invalid);
    }
    let Ok((_, claims, _)) = services_jwt::jws_parts(&parts) else {
        return Ok(Oembed::Invalid);
    };
    let Some(issuer) = claims.get("iss").and_then(|v| v.as_str()) else {
        return Ok(Oembed::MissingTool);
    };
    let root = req.ctx.domain_root_account.id;
    let Some(key) = db::find_active_tool_secret_by_consumer_key(pool, root, issuer).await? else {
        return Ok(Oembed::MissingTool);
    };
    let claims = match services_jwt::jose_decode(token.as_bytes(), Some(key.as_bytes())) {
        Ok(Jose::Jws(claims)) => claims,
        Err(JoseError::InvalidFormat) => return Ok(Oembed::Invalid),
        _ => return Ok(Oembed::Denied("Error validating oembed_token signature".into())),
    };
    let now = req.ctx.clock.now_naive();
    let ts = now.and_utc().timestamp();
    let me = req.ctx.login.as_ref().ok_or(Fallback::LOGIN_REQUIRED)?.user.id;
    let (lti_id, stored) = db::user_lti_ids(pool, me).await?;
    let generated = if stored.is_none() {
        let shard = canvas_db::default_shard_id(pool).await?;
        let asset = format!("user_{}", shard * canvas_core::id::IDS_PER_SHARD + me);
        Some(super::lti::crypto::hmac_sha1_hex(&asset, req.ctx.app.encryption_keys.current()))
    } else {
        None
    };
    let aud = crate::security_yml::lti_iss().unwrap_or("https://canvas.instructure.com");
    let sub = claims.get("sub").and_then(|v| v.as_str());
    let mut error = services_jwt::validate_standard_claims(&claims, aud, ts, "sub", "jti").into_iter().next();
    if error.is_none() {
        let text = |v: &serde_json::Value| v.as_str().map(str::to_owned).unwrap_or_else(|| v.to_string());
        let nonce = format!("nonce:{}:{}", text(&claims["sub"]), text(&claims["jti"]));
        let iat = claims["iat"].as_f64().unwrap_or_default() as i64;
        let exp = claims["exp"].as_f64().unwrap_or_default() as i64;
        let age = exp.saturating_sub(iat).min(i64::MAX - ts - 60);
        if !super::lti::ims_services::check_and_store_nonce_redis(&nonce, iat, age, ts)? {
            error = Some("the 'jti' is invalid".into());
        }
    }
    // same_user? computes and persists the user's opaque id even if the
    // assertions fail. There is no proxy retry after the nonce is stored.
    if let Some(id) = &generated {
        db::set_user_lti_context_id(pool, me, id, now).await.map_err(|_| Fallback::AFTER_WRITE)?;
    }
    if !sub.is_some_and(|s| Some(s) == stored.as_deref().or(generated.as_deref()) || Some(s) == lti_id.as_deref()) {
        return Ok(Oembed::Denied("The current user has changed".into()));
    }
    if let Some(message) = error {
        return Ok(Oembed::Denied(message));
    }
    // ExternalContentController rescues retrieval/parse errors to {}.
    let item = async {
        let endpoint = claims.get("endpoint")?.as_str()?;
        let url = api::params::cgi_escape(claims.get("url")?.as_str()?);
        let sep = if endpoint.contains('?') { '&' } else { '?' };
        let uri = format!("{endpoint}{sep}url={url}&format=json");
        let res = crate::canvas_http::get(&uri, 3, req.ctx.app.test_mode).await.ok()?;
        convert_oembed(serde_json::from_slice(&res.body).ok()?)
    }.await.unwrap_or_else(|| serde_json::json!({}));
    Ok(Oembed::Item(item))
}

/// Lti::ContentItemConverter.convert_oembed
fn convert_oembed(data: serde_json::Value) -> Option<serde_json::Value> {
    use serde_json::{Value, json};
    let kind = data["type"].as_str()?;
    let url = data["url"].as_str().unwrap_or_default();
    let (text, media, target) = match kind {
        "photo" if url.starts_with("http") => {
            let media = [data["text"].as_str().unwrap_or_default(), url].into_iter()
                .map(crate::file_store::mimetype).find(|m| *m != "unknown/unknown").unwrap_or("image");
            (&data["title"], media, "embed")
        }
        "link" if url.starts_with("http") || url.starts_with("mailto") => (&data["text"], "text/html", "window"),
        "video" | "rich" => (&data["html"], "text/html", "embed"),
        _ => return Some(Value::Null),
    };
    let mut placement = json!({});
    for (key, field) in [("displayHeight","height"),("displayWidth","width")] {
        if !data[field].is_null() {
            placement[key] = data[field].clone();
        }
    }
    placement["presentationDocumentTarget"] = json!(target);
    let mut item = json!({});
    for (key, value) in [("text",text),("title",&data["title"]),("url",&data["url"])] {
        if !value.is_null() {
            item[key] = value.clone();
        }
    }
    item["placementAdvice"] = placement;
    item["mediaType"] = json!(media);
    item["@type"] = json!("ContentItem");
    if !data["url"].is_null() {
        item["@id"] = data["url"].clone();
    }
    Some(item)
}

/// Renders `shared/errors/400_message.html.erb` (400 HTML Page Error).
pub(crate) async fn render_400_page_req(
    mut req: crate::page::Req,
    message: Option<&'static str>,
    anonymous: bool,
) -> Result<Response, Fallback> {
    let json_request = !req.html_format;
    req.html_format = true;
    let shell = if anonymous || req.ctx.login.is_none() {
        crate::page::Shell::load_anonymous(&req).await?
    } else {
        crate::page::Shell::load(&req).await?
    };
    let url = format!("{}://{}{}", req.scheme, req.host, req.fullpath);
    let roles = if anonymous { None } else { req.ctx.login.as_ref().map(|_| shell.roles().join(",")) };
    let email = if anonymous {
        Some(String::new())
    } else {
        match req.ctx.login.as_ref() {
            Some(l) => canvas_db::chrome_counts::user_email(req.ctx.app.db.default_pool(), l.user.id).await?,
            None => Some(String::new()),
        }
    };
    let msg_html = match message {
        Some(m) => format!("\n    <p>Error: {}</p>", crate::redirect::html_escape(m)),
        None => String::new(),
    };
    let content = format!(
        "<div class=\"ic-Error-page\">\n  \
         <img class=\"ic-Error-img\" role=\"presentation\" alt=\"\" aria-hidden=\"true\" src=\"/images/500_pageerror.svg\">\n  \
         <h1>Page Error</h1>\n  \
         <p>Something broke unexpectedly.\n    \
         <br>If you have a moment, <a href=\"#\" class=\"submit_error_link\">click here to tell us what happened</a>.</p>{msg_html}\n  \
         <div class=\"ic-Error-form\">\n    {}\n  </div>\n</div>",
        crate::page::error_pages::error_form("400", &url, roles.as_deref(), email.as_deref()),
    );
    let mut env = serde_json::Map::new();
    if !json_request {
        env.insert("SENTRY_BOOT_MESSAGE".into(), serde_json::json!("Invalid authenticity token on post"));
    }
    let page = crate::page::Page {
        title: Some("Page Error".into()),
        body_classes: vec!["full-width"],
        js_bundles: vec!["error_form"],
        env,
        content,
        js_env_from_view: json_request,
        skip_translation_preload: true,
        ..crate::page::Page::default()
    };
    let mut res = crate::page::render(&req, &shell, page).await?;
    *res.status_mut() = StatusCode::BAD_REQUEST;
    let h = res.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    h.remove(header::PRAGMA);
    Ok(res)
}

// ---------------------------------------------------------------------------
// GET /block_editors/:id (`BlockEditorsController#show`)
// ---------------------------------------------------------------------------

async fn block_editor_show(State(app): State<AppState>, Path(raw_id): Path<String>, req: Request) -> Response {
    let req_headers = req.headers().clone();
    let rc = req.extensions().get::<crate::request_context::RequestContext>().cloned();
    page::serve(app, req, move |req| block_editor_show_page(req, raw_id, req_headers, rc)).await
}

async fn block_editor_show_page(
    mut req: Req,
    raw_id: String,
    req_headers: axum::http::HeaderMap,
    rc: Option<crate::request_context::RequestContext>,
) -> Result<Response, Fallback> {
    req.ctx.localized = true;
    if req.ctx.login.as_ref().is_none_or(|l| l.pseudonym.is_none()) {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    let id = parse_local_id_req(&req, &raw_id).await?;
    let pool = req.ctx.app.db.default_pool();
    let Some(be) = canvas_db::misc_rows::find_block_editor(pool, id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let shell = Shell::load(&req).await?;
    // BlockEditor belongs to a WikiPage. Loading the page through the
    // policy loader includes its wiki, group or course and enrollments.
    let can_read = match be.context_type.as_str() {
        "WikiPage" => {
            use canvas_policy::ids::{AccountId, UserId};
            use canvas_policy::wiki_page::{WikiScope, load_wiki};
            let user = UserId(shell.user.id);
            let facts = load_wiki(pool, &WikiScope {
                users: vec![user],
                accounts: vec![AccountId(shell.root.id), AccountId(shell.site_admin)],
                wiki_pages: vec![be.context_id],
                ..Default::default()
            }).await?;
            let wp = facts.wiki.wiki_pages.get(&be.context_id).ok_or_else(|| Fallback::nil_method("grants_right?"))?;
            let env = canvas_flags::Env {
                pool,
                registry: &req.ctx.app.flags,
                site_admin_id: Some(shell.site_admin),
                domain_root_account_id: Some(shell.root.id),
                local: req.ctx.app.test_mode,
            };
            crate::policy_flags::PolicyFlags::new(&req.ctx.app.flags)
                .settle(&env, |flags| {
                    canvas_policy::Policy::new(&facts, flags, req.ctx.clock.now_naive()).wiki_page_can_read(wp, Some(user))
                })
                .await?
        }
        "Course" => CourseShell::load_any_root(&req, &shell, be.context_id, &["read"]).await?.can("read"),
        "Account" => AccountShell::load_any_root(&req, &shell, be.context_id, &["read"]).await?.can("read"),
        _ => return Err(Fallback::nil_method("grants_right?")),
    };
    if !can_read {
        let heading_tag = if req.params.get("embedded").is_some_and(|v| !v.is_empty()) { "h3" } else { "h1" };
        let l = shell.locale.as_str();
        let heading = crate::redirect::html_escape(&crate::i18n::t_inferred(l, "Access Denied", &[]));
        let content = format!(
            "<div id=\"unauthorized_message\" class=\"ic-Error-page\">\n\
             \x20\x20\x20\x20  <img class=\"ic-Error-img\" role=\"presentation\" alt=\"\" aria-hidden=\"true\" src=\"/images/401_permissions.svg\">\n\
             \x20\x20\x20\x20  <{heading_tag}>{heading}</{heading_tag}>\n\
             </div>\n\
             <div id=\"react-router-portals\"></div>"
        );
        let bare_body = if shell.acting_as().is_some() {
            r#"<body class="full-width bare-layout is-masquerading-or-student-view">"#.to_string()
        } else {
            r#"<body class="full-width bare-layout">"#.to_string()
        };
        let p = Page {
            // The ERB provide block includes the surrounding newlines.
            title: Some(format!("\n  {}\n", crate::i18n::t(l, "shared.unauthorized.titles.unauthorized_action", "Unauthorized", &[]))),
            bare: true,
            bare_body: Some(bare_body),
            js_env_from_view: true,
            content,
            ..Page::default()
        };
        let mut res = page::render(&req, &shell, p).await?;
        *res.status_mut() = StatusCode::UNAUTHORIZED;
        ensure_web_session_cookie(&req.ctx, &req_headers, rc.as_ref(), &mut res).await;
        return Ok(res);
    }

    let blocks: serde_json::Value = serde_json::from_str(&be.blocks_json).unwrap_or(serde_json::json!([]));
    let mut env = serde_json::Map::new();
    env.insert(
        "block_editor_attributes".into(),
        serde_json::json!({
            "id": be.id,
            "version": be.editor_version,
            "blocks": blocks,
        }),
    );
    let loading = crate::redirect::html_escape(&crate::i18n::t_inferred(&shell.locale, "Loading...", &[]));
    let p = Page {
        bare: true,
        js_bundles: vec!["block_editor_iframe_content"],
        env,
        content: format!("<div id='block_editor_viewer_container'>{loading}</div>"),
        ..Page::default()
    };
    let mut res = page::render(&req, &shell, p).await?;
    // `@embeddable = true` skips `frame-ancestors` CSP header.
    res.headers_mut().remove(header::CONTENT_SECURITY_POLICY);
    ensure_web_session_cookie(&req.ctx, &req_headers, rc.as_ref(), &mut res).await;
    Ok(res)
}

async fn parse_local_id_req(req: &Req, raw: &str) -> Result<i64, Fallback> {
    let trimmed = raw.trim();
    let gid = canvas_core::id::GlobalId::parse(trimmed).ok_or(Fallback::NOT_FOUND)?;
    if gid.shard() != 0 {
        let default_shard = canvas_db::default_shard_id(req.ctx.app.db.default_pool()).await?;
        if gid.shard() != default_shard {
            return Err(Fallback::NOT_FOUND);
        }
    }
    let local = gid.local();
    if local <= 0 {
        return Err(Fallback::NOT_FOUND);
    }
    Ok(local)
}

// ---------------------------------------------------------------------------
// GET /accounts/:account_id/analytics_hub (`AnalyticsHubController#show`)
// ---------------------------------------------------------------------------

async fn analytics_hub_show(State(app): State<AppState>, Path(account): Path<String>, req: Request) -> Response {
    page::serve(app, req, move |req| analytics_hub_show_page(req, account)).await
}

async fn analytics_hub_show_page(mut req: Req, raw_account: String) -> Result<Response, Fallback> {
    req.ctx.localized = true;
    let account_id = page::account_id_param(&req, &raw_account).await?;
    if req.ctx.login.is_none() {
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new(
            "Account",
            account_id,
            Some("analytics_hub"),
        )));
    }
    let shell = Shell::load(&req).await?;
    let ctx = AccountShell::load_any_root(&req, &shell, account_id, &["view_analytics_hub"]).await?;
    if !ctx.can("view_analytics_hub") {
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt {
            ctx: Some(("Account", account_id)),
            tab: None,
            page_no_cache: true,
            ..Default::default()
        }));
    }
    let pool = req.ctx.app.db.default_pool();
    let cfg = private_yaml_config(pool, req.ctx.app.test_mode, "analytics_hub.yml").await;
    let launch_url = cfg.get("launch_url").cloned().unwrap_or(serde_json::Value::Null);
    let backend_url = cfg.get("backend_url").cloned().unwrap_or(serde_json::Value::Null);

    let root_id = ctx.account.root_account_id.filter(|&id| id != 0).unwrap_or(ctx.account.id);
    let ext_keys = canvas_db::misc_rows::external_integration_keys(pool, root_id, "Account").await?;
    let sf_country = ext_keys
        .iter()
        .find(|(k, _)| k == "salesforce_billing_country_code")
        .map(|(_, v)| v.clone());
    let sf_org = ext_keys
        .iter()
        .find(|(k, _)| k == "salesforce_org_type")
        .map(|(_, v)| v.clone());

    let mut env = serde_json::Map::new();
    env.insert(
        "ANALYTICS_HUB".into(),
        serde_json::json!({
            "ACCOUNT_ID": ctx.account.id.to_string(),
            "SF_BILLING_COUNTRY_CODE": sf_country,
            "SF_ORG_TYPE": sf_org,
        }),
    );
    let p = ctx.page(Page {
        title: Some("Analytics Hub".into()),
        body_classes: vec!["full-width padless-content"],
        crumbs: vec![Crumb::text("Analytics Hub")],
        active_tab: Some("analytics_hub".into()),
        deferred_js_bundles: vec!["analytics_hub"],
        remotes: Some(serde_json::json!({
            "analytics_hub": {
                "launch_url": launch_url,
                "backend_url": backend_url,
            }
        })),
        env,
        content: String::new(),
        ..Page::default()
    });
    page::render(&req, &shell, p).await
}

pub(crate) async fn private_yaml_config(pool: &canvas_db::PgPool, test_mode: bool, key: &str) -> serde_json::Map<String, serde_json::Value> {
    let raw = crate::dynamic_settings::find(None)
        .tree("private")
        .get_failsafe(Some(pool), test_mode, key)
        .await;
    let Some(raw) = raw else {
        return serde_json::Map::new();
    };
    let Ok(docs) = yaml_rust2::YamlLoader::load_from_str(&raw) else {
        return serde_json::Map::new();
    };
    let Some(doc) = docs.into_iter().next() else {
        return serde_json::Map::new();
    };
    match yaml_to_json_simple(&doc) {
        serde_json::Value::Object(map) => map,
        _ => serde_json::Map::new(),
    }
}

fn yaml_to_json_simple(y: &yaml_rust2::Yaml) -> serde_json::Value {
    match y {
        yaml_rust2::Yaml::Real(s) => s
            .parse::<f64>()
            .ok()
            .and_then(serde_json::Number::from_f64)
            .map(serde_json::Value::Number)
            .unwrap_or(serde_json::Value::Null),
        yaml_rust2::Yaml::Integer(i) => serde_json::json!(i),
        yaml_rust2::Yaml::String(s) => serde_json::Value::String(s.clone()),
        yaml_rust2::Yaml::Boolean(b) => serde_json::Value::Bool(*b),
        yaml_rust2::Yaml::Array(a) => serde_json::Value::Array(a.iter().map(yaml_to_json_simple).collect()),
        yaml_rust2::Yaml::Hash(h) => {
            let mut m = serde_json::Map::new();
            for (k, v) in h {
                let ks = match k {
                    yaml_rust2::Yaml::String(s) => s.clone(),
                    yaml_rust2::Yaml::Integer(i) => i.to_string(),
                    yaml_rust2::Yaml::Boolean(b) => b.to_string(),
                    _ => continue,
                };
                m.insert(ks, yaml_to_json_simple(v));
            }
            serde_json::Value::Object(m)
        }
        _ => serde_json::Value::Null,
    }
}

// ---------------------------------------------------------------------------
// GET /courses/:course_id/item_banks(/*path) (`ItemBanksController#show`)
// ---------------------------------------------------------------------------

async fn item_banks_show(State(app): State<AppState>, Path(course): Path<String>, req: Request) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| item_banks_show_page(req, course, headers)).await
}

async fn item_banks_show_sub(
    State(app): State<AppState>,
    Path((course, _path)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| item_banks_show_page(req, course, headers)).await
}

async fn item_banks_show_page(mut req: Req, raw_course: String, headers: HeaderMap) -> Result<Response, Fallback> {
    req.ctx.localized = true;
    let cid = parse_local_id_req(&req, &raw_course).await?;
    let pool = req.ctx.app.db.default_pool();
    let Some(course_row) = canvas_db::misc_rows::find_course_public_meta(pool, cid).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    if course_row.workflow_state == "deleted" {
        return Err(Fallback::NOT_FOUND);
    }
    if req.ctx.login.is_none() && !(course_row.is_public && course_row.workflow_state == "available") {
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new(
            "Course",
            cid,
            Some("item_banks"),
        )));
    }
    let shell = if req.ctx.login.is_some() {
        Shell::load(&req).await?
    } else {
        Shell::load_anonymous(&req).await?
    };
    let ctx = CourseShell::load_any_root(
        &req,
        &shell,
        cid,
        &["read", "manage_files_add", "manage_files_edit", "read_as_admin"],
    )
    .await?;

    // `before_action :rce_js_env` runs before `show`
    let mut env = serde_json::Map::new();
    let account_chain = canvas_db::page_env_store::account_chain_settings(pool, ctx.course.account_id).await?;
    crate::page::rce::insert_rce_js_env(
        &mut env,
        &crate::page::rce::RceInputs {
            pool,
            test_mode: req.ctx.app.test_mode,
            domain: &req.host,
            has_user: req.ctx.login.is_some(),
            context: crate::page::rce::RceContext::Course {
                account_id: ctx.course.account_id,
                can_upload_files: ctx.can("manage_files_add"),
                can_edit_files: ctx.can("manage_files_edit"),
                read_as_admin: ctx.can("read_as_admin"),
                files_tab_enabled: ctx.tab_enabled(page::nav::TAB_FILES),
            },
            account_chain: Some(&account_chain),
        },
    )
    .await?;

    if !ctx.can("read") {
        let opts = crate::routes::discussions::pages::CourseUnauthOpts {
            env,
            active_tab: Some("item_banks"),
            ..Default::default()
        };
        return crate::routes::discussions::pages::render_course_unauthorized(&req, &shell, ctx, &headers, opts).await;
    }

    let l = shell.locale.as_str();
    let crumb_label = crate::i18n::t(l, "crumbs.item_banks", "Item Banks", &[]);
    let context_url = format!("{}/courses/{cid}/item_banks", req.base_url());
    let crumb = Crumb::link(crumb_label, context_url.clone());

    let root_on = shell.flag(Owner::Root, "ams_root_account_integration");
    let course_on = if root_on {
        let fenv = canvas_flags::Env {
            pool,
            registry: &req.ctx.app.flags,
            site_admin_id: Some(shell.site_admin),
            domain_root_account_id: Some(shell.root.id),
            local: req.ctx.app.test_mode,
        };
        let target = canvas_flags::Target::existing(&fenv, canvas_db::feature_flags::ContextRef::Course(cid))
            .await
            .map_err(crate::api::raised::db_err)?;
        fenv.feature_enabled(&target, "ams_course_integration")
            .await
            .map_err(crate::api::raised::db_err)?
    } else {
        false
    };

    if !(root_on && course_on) {
        let p = ctx.page(Page {
            crumbs: vec![crumb],
            active_tab: Some("item_banks".into()),
            env,
            ..Page::default()
        });
        return crate::page::error_pages::render_404_message(&req, &shell, &headers, p).await;
    }

    env.insert("context_url".into(), serde_json::json!(context_url));
    let cfg = private_yaml_config(pool, req.ctx.app.test_mode, "ams.yml").await;
    let launch_url = cfg
        .get("item_management_launch_url")
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    let api_url = cfg.get("api_url").cloned().unwrap_or(serde_json::Value::Null);
    let p = ctx.page(Page {
        crumbs: vec![crumb],
        active_tab: Some("item_banks".into()),
        body_classes: vec!["full-width padless-content"],
        remotes: Some(serde_json::json!({
            "ams": {
                "launch_url": launch_url,
                "api_url": api_url,
            }
        })),
        env,
        content: r#"<div id="ams_container"></div>"#.into(),
        ..Page::default()
    });
    page::render(&req, &shell, p).await
}

// ---------------------------------------------------------------------------
// GET /career(/*) (`CareerController#show`)
// ---------------------------------------------------------------------------

enum CareerCtx {
    None,
    Account(String),
    Course(String),
}

async fn career_show_dispatch(app: AppState, req: Request, cctx: CareerCtx) -> Response {
    let req_headers = req.headers().clone();
    let rc = req.extensions().get::<crate::request_context::RequestContext>().cloned();
    let activity = req.extensions().get::<crate::activity::ActivitySlot>().cloned();
    page::serve(app, req, move |req| career_show_page(req, cctx, req_headers, rc, activity)).await
}

async fn career_show_root(State(app): State<AppState>, req: Request) -> Response {
    career_show_dispatch(app, req, CareerCtx::None).await
}

async fn career_show_path(State(app): State<AppState>, Path(_path): Path<String>, req: Request) -> Response {
    career_show_dispatch(app, req, CareerCtx::None).await
}

async fn career_show_account(State(app): State<AppState>, Path(account): Path<String>, req: Request) -> Response {
    career_show_dispatch(app, req, CareerCtx::Account(account)).await
}

async fn career_show_account_sub(
    State(app): State<AppState>,
    Path((account, _path)): Path<(String, String)>,
    req: Request,
) -> Response {
    career_show_dispatch(app, req, CareerCtx::Account(account)).await
}

async fn career_show_course(State(app): State<AppState>, Path(course): Path<String>, req: Request) -> Response {
    career_show_dispatch(app, req, CareerCtx::Course(course)).await
}

async fn career_show_course_sub(
    State(app): State<AppState>,
    Path((course, _path)): Path<(String, String)>,
    req: Request,
) -> Response {
    career_show_dispatch(app, req, CareerCtx::Course(course)).await
}

async fn career_show_page(
    mut req: Req,
    cctx: CareerCtx,
    req_headers: axum::http::HeaderMap,
    rc: Option<crate::request_context::RequestContext>,
    activity: Option<crate::activity::ActivitySlot>,
) -> Result<Response, Fallback> {
    req.ctx.localized = true;
    let pool = req.ctx.app.db.default_pool();

    use canvas_db::feature_flags::ContextRef;
    use serde_json::{Map, Value, json};

    // get_context runs even when allow_public_horizon_access skips require_user.
    let (target, public) = match &cctx {
        CareerCtx::Account(raw) => {
            let aid = page::account_id_param(&req, raw).await?;
            (Some(ContextRef::Account(aid)), false)
        }
        CareerCtx::Course(raw) => {
            let cid = parse_local_id_req(&req, raw).await?;
            let c = canvas_db::nav_tabs::course(pool, cid).await?.ok_or(Fallback::NOT_FOUND)?;
            if c.workflow_state == "deleted" {
                return Err(Fallback::NOT_FOUND);
            }
            if let (Some(login), Some(slot)) = (req.ctx.login.as_ref(), activity.as_ref())
                && let Some(enrollment) =
                    canvas_db::recent_activity::find_context_enrollment(pool, cid, login.user.id).await?
            {
                slot.set(crate::activity::PendingActivity { enrollment, clock: req.ctx.clock });
            }
            let public = req.ctx.login.is_none() && c.horizon_course && c.workflow_state == "available"
                && canvas_db::misc_rows::find_course_public_meta(pool, cid).await?.is_some_and(|c| c.is_public)
                && crate::policy_flags::enabled(&req.ctx, ContextRef::Account(c.account_id), "horizon_course_setting").await?;
            (Some(ContextRef::Course(cid)), public)
        }
        CareerCtx::None => (None, false),
    };
    const THEME: &str = "content_only=true&force_classic=true&hide_global_nav=true&instui_theme=career";
    let (app, config) = if let Some(me) = req.ctx.user_id() {
        let experience = super::gated::career_experience(&req.ctx, &req_headers, me, target).await?;
        (experience.current, experience.config)
    } else if public {
        ("career_learner", super::gated::career_config(&req.ctx).await?)
    } else if let Some(ContextRef::Account(id)) = target
        && req.html_format && super::gated::horizon_account(&req.ctx, id).await?
    {
        let cookie = req_headers.get(header::COOKIE).and_then(|c| c.to_str().ok());
        let mut res = crate::routes::auth::login_redirect::redirect_to_login(&req, cookie)?;
        if let Some(location) = res.headers().get(header::LOCATION).and_then(|v| v.to_str().ok()) {
            let sep = if location.contains('?') { '&' } else { '?' };
            let url = HeaderValue::from_str(&format!("{location}{sep}{THEME}")).map_err(|_| Fallback::TEMPLATE_ERROR)?;
            res.headers_mut().insert(header::LOCATION, url);
        }
        return Ok(res);
    } else {
        return Err(Fallback::LOGIN_REQUIRED);
    };
    if app == "academic" {
        let loc = format!("{}/?{THEME}", req.base_url());
        let mut res = cache_buster(false, crate::redirect::found(&loc));
        ensure_web_session_cookie(&req.ctx, &req_headers, rc.as_ref(), &mut res).await;
        return Ok(res);
    }
    let shell = if public { Shell::load_anonymous(&req).await? } else { Shell::load_k5(&req).await? };
    let mut features = Map::new();
    let root = ContextRef::Account(shell.root.id);
    for flag in [
        "horizon_hris_integrations", "horizon_user_profile_page", "horizon_manual_dashboard_builder",
        "horizon_learning_library", "horizon_learning_library_ms2", "horizon_learning_library_ms3",
        "horizon_chart_view", "horizon_native_permissions_page", "horizon_block_content_editor",
        "horizon_native_inbox", "horizon_study_tools", "horizon_autopilot",
    ] {
        features.insert(flag.into(), json!(crate::policy_flags::enabled(&req.ctx, root, flag).await?));
    }
    let mut env = Map::new();
    env.insert("CANVAS_CAREER".into(), json!({"FEATURES": features}));
    let limit = canvas_db::settings::get(pool, "max_group_conversation_size").await?
        .map_or(100, |s| crate::api::paginate::ruby_to_i(&s));
    env.insert("MAX_GROUP_CONVERSATION_SIZE".into(), json!(limit));
    let (remote, launch_key) = if app == "career_learning_provider" {
        ("canvas_career_learning_provider", "learning_provider_launch_url")
    } else {
        ("canvas_career_learner", "learner_launch_url")
    };
    let mut remotes = Map::new();
    remotes.insert(remote.into(), config[launch_key].clone());
    // Config#public_app_config exposes only the public subtree.
    let mut public_config = config["public_app_config"].clone();
    let Some(hosts) = public_config.get_mut("hosts").and_then(Value::as_object_mut) else {
        // CareerController has already called js_env and remote_env
        // when an unconfigured Config#public_app_config raises.
        let method = if public_config.is_null() { "[]" } else { "[]=" };
        crate::after_write::note_page(Page { env, remotes: Some(Value::Object(remotes)), ..Page::default() });
        return Err(Fallback::nil_method(method));
    };
    hosts.insert("canvas".into(), json!(req.base_url()));
    public_config["experience_mode"] = json!(if shell.root_settings.truthy("horizon_academic_mode") { "academic" } else { "career" });
    remotes.insert("canvas_career_config".into(), public_config);
    let page = Page {
        bare: true,
        deferred_js_bundles: vec!["canvas_career"],
        env,
        remotes: Some(Value::Object(remotes)),
        ..Page::default()
    };
    let page = match target {
        Some(ContextRef::Course(id)) => CourseShell::load_opts(
            &req, &shell, id, &[],
            page::LoadOpts { any_root: true, k5: true, horizon: true, borderless: true, ..Default::default() },
        ).await?.page(page),
        Some(ContextRef::Account(id)) => AccountShell::load_borderless(&req, &shell, id, &[]).await?.page(page),
        _ => page,
    };
    page::render(&req, &shell, page).await
}

// ---------------------------------------------------------------------------
// SupportHelpers::AssetProcessorController
// ---------------------------------------------------------------------------

async fn ap_submission_details(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, ap_submission_details_action).await
}

async fn ap_bulk_resubmit(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, ap_bulk_resubmit_action).await
}

async fn ap_bulk_resubmit_discussion(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, ap_bulk_resubmit_discussion_action).await
}

fn plain_text(status: StatusCode, body: String) -> Response {
    let mut res = Response::new(axum::body::Body::from(body));
    *res.status_mut() = status;
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    res
}

fn enqueued_fixer(call: &Call, fixer_name: &str) -> Response {
    let [hi, lo] = crate::routes::auth::crypto::random_bytes::<2>();
    let job_id = call.ctx.clock.now().timestamp() + i64::from(u16::from_be_bytes([hi, lo]) % 1000);
    plain_text(StatusCode::OK, format!("Enqueued {fixer_name} #{job_id}..."))
}

async fn parse_ap_id(call: &Call, raw: &str) -> Result<i64, Fallback> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Fallback::NOT_FOUND);
    }
    let gid = canvas_core::id::GlobalId::parse(trimmed).ok_or(Fallback::NOT_FOUND)?;
    if gid.shard() != 0 {
        let default_shard = canvas_db::default_shard_id(call.ctx.app.db.default_pool()).await?;
        if gid.shard() != default_shard {
            return Err(Fallback::NOT_FOUND);
        }
    }
    let local = gid.local();
    if local <= 0 {
        return Err(Fallback::NOT_FOUND);
    }
    Ok(local)
}

fn opt_iso(dt: Option<chrono::NaiveDateTime>) -> serde_json::Value {
    match dt {
        Some(t) => serde_json::Value::String(api::json::time(t.and_utc())),
        None => serde_json::Value::Null,
    }
}

fn dot_time(updated: Option<chrono::NaiveDateTime>, created: Option<chrono::NaiveDateTime>) -> String {
    updated
        .or(created)
        .map(|t| t.format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_else(|| "N/A".to_string())
}

async fn ap_submission_details_action(call: Call) -> Result<Response, Fallback> {
    if let Some(res) = crate::routes::sis_jobs::require_site_admin_permission(&call, "update").await? {
        return Ok(res);
    }
    let Some(raw_asg) = call.params.get("assignment_id").filter(|s| !s.is_empty()) else {
        return Ok(call.error(ApiError::param_missing("assignment_id")));
    };
    let Some(raw_stu) = call.params.get("student_id").filter(|s| !s.is_empty()) else {
        return Ok(call.error(ApiError::param_missing("student_id")));
    };
    let graph_format = call.params.get("graph") == Some("true");

    let asg_id = parse_ap_id(&call, raw_asg).await?;
    let stu_id = raw_stu.trim().parse::<i64>().unwrap_or(0);
    let pool = call.ctx.app.db.default_pool();

    let Some(asg) = canvas_db::misc_rows::find_ap_assignment(pool, asg_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(sub) = canvas_db::misc_rows::find_ap_submission(pool, asg.id, stu_id).await? else {
        return Ok(call.error(ApiError::Json(
            StatusCode::NOT_FOUND,
            serde_json::json!({ "error": "Submission not found" }),
        )));
    };

    let processors = canvas_db::misc_rows::list_ap_processors(pool, asg.id).await?;
    let assets = canvas_db::misc_rows::list_ap_assets(pool, sub.id).await?;
    let asset_ids: Vec<i64> = assets.iter().map(|a| a.id).collect();
    let reports = canvas_db::misc_rows::list_ap_asset_reports(pool, &asset_ids).await?;

    // Unique tools in order of appearance on `asset_processors`
    let mut tool_ids_ordered: Vec<i64> = Vec::new();
    for p in &processors {
        if !tool_ids_ordered.contains(&p.context_external_tool_id) {
            tool_ids_ordered.push(p.context_external_tool_id);
        }
    }
    let raw_tools = canvas_db::misc_rows::list_ap_tools(pool, &tool_ids_ordered).await?;
    let mut tools = Vec::new();
    for tid in &tool_ids_ordered {
        if let Some(t) = raw_tools.iter().find(|r| r.id == *tid) {
            tools.push(t.clone());
        }
    }
    let handlers = canvas_db::misc_rows::list_ap_notice_handlers(pool, &tool_ids_ordered).await?;

    if graph_format {
        let mut dot: Vec<String> = Vec::new();
        dot.push("digraph AssetProcessorGraph {".into());
        dot.push("  // Graph styling".into());
        dot.push("  graph [rankdir=LR, fontsize=12, pad=0.5];".into());
        dot.push(r#"  node [shape=box, style="filled,rounded"];"#.into());
        dot.push(String::new());

        let draw = |dot: &mut Vec<String>,
                    name: &str,
                    id: i64,
                    color: &str,
                    wf: Option<&str>,
                    attrs: &[(&str, String)],
                    upd: Option<chrono::NaiveDateTime>,
                    cre: Option<chrono::NaiveDateTime>| {
            let mut lines = vec![name.to_string()];
            for (k, v) in attrs {
                lines.push(format!("{k}: {v}"));
            }
            lines.push(format!("Modified: {}", dot_time(upd, cre)));
            let fill = if wf == Some("deleted") { "#CCCCCC" } else { color };
            let node_id = format!("{}_{}", name.replace(' ', ""), id);
            dot.push(format!(
                "  {node_id} [fillcolor=\"{fill}\" label=\"{}\"];",
                lines.join("\\n")
            ));
        };

        draw(
            &mut dot,
            "Assignment",
            asg.id,
            "#D5F5E3",
            None,
            &[
                ("Name", asg.title.clone().unwrap_or_default()),
                ("ID", asg.id.to_string()),
            ],
            asg.updated_at,
            asg.created_at,
        );
        draw(
            &mut dot,
            "Submission",
            sub.id,
            "#D6EAF8",
            Some(&sub.workflow_state),
            &[
                ("ID", sub.id.to_string()),
                ("Attempt", sub.attempt.map(|a| a.to_string()).unwrap_or_default()),
            ],
            sub.updated_at,
            sub.created_at,
        );
        for t in &tools {
            draw(
                &mut dot,
                "Tool",
                t.id,
                "#FCF3CF",
                Some(&t.workflow_state),
                &[("ID", t.id.to_string())],
                t.updated_at,
                t.created_at,
            );
        }
        for h in &handlers {
            draw(
                &mut dot,
                "Notice Handler",
                h.id,
                "#F5CBA7",
                Some(&h.workflow_state),
                &[("ID", h.id.to_string()), ("Type", h.notice_type.clone())],
                Some(h.updated_at),
                Some(h.created_at),
            );
        }
        for p in &processors {
            draw(
                &mut dot,
                "Asset Processor",
                p.id,
                "#E59866",
                Some(&p.workflow_state),
                &[("ID", p.id.to_string())],
                Some(p.updated_at),
                Some(p.created_at),
            );
        }
        for a in &assets {
            let mut attrs = vec![
                ("ID", a.id.to_string()),
                ("Attempt", a.submission_attempt.map(|x| x.to_string()).unwrap_or_default()),
                ("Attachment ID", a.attachment_id.map(|x| x.to_string()).unwrap_or_default()),
            ];
            if let Some(dn) = a.attachment_display_name.as_deref().filter(|s| !s.is_empty()) {
                attrs.push(("Attachment", dn.to_string()));
            }
            draw(&mut dot, "Asset", a.id, "#D2B4DE", None, &attrs, Some(a.updated_at), Some(a.created_at));
        }
        for r in &reports {
            draw(
                &mut dot,
                "Asset Report",
                r.id,
                "#F9E79F",
                Some(&r.workflow_state),
                &[
                    ("ID", r.id.to_string()),
                    ("Progress", r.processing_progress.clone()),
                    ("Type", r.report_type.clone()),
                    ("Priority", r.priority.to_string()),
                ],
                Some(r.updated_at),
                Some(r.created_at),
            );
        }

        dot.push(String::new());
        dot.push("  // Relationships".into());
        dot.push(format!("  Assignment_{} -> Submission_{};", asg.id, sub.id));
        for p in &processors {
            dot.push(format!("  Tool_{} -> AssetProcessor_{};", p.context_external_tool_id, p.id));
        }
        for h in &handlers {
            dot.push(format!("  Tool_{} -> NoticeHandler_{};", h.context_external_tool_id, h.id));
        }
        for a in &assets {
            dot.push(format!("  Submission_{} -> Asset_{};", sub.id, a.id));
        }
        for r in &reports {
            dot.push(format!("  Asset_{} -> AssetReport_{};", r.lti_asset_id, r.id));
            dot.push(format!("  AssetProcessor_{} -> AssetReport_{};", r.lti_asset_processor_id, r.id));
        }
        dot.push("}".into());
        return Ok(plain_text(StatusCode::OK, dot.join("\n")));
    }

    // JSON response — note `assignments` has `title` (not `name`), so
    // `assignment.attributes.slice("id", "name", "created_at", "updated_at")` omits `name`.
    let body = serde_json::json!({
        "assignment": {
            "id": asg.id,
            "created_at": opt_iso(asg.created_at),
            "updated_at": opt_iso(asg.updated_at),
        },
        "submission": {
            "id": sub.id,
            "attempt": sub.attempt,
            "workflow_state": sub.workflow_state,
            "submitted_at": opt_iso(sub.submitted_at),
            "created_at": opt_iso(sub.created_at),
            "updated_at": opt_iso(sub.updated_at),
        },
        "asset_processors": processors.iter().map(|p| serde_json::json!({
            "id": p.id,
            "title": p.title,
            "url": p.url,
            "context_external_tool_id": p.context_external_tool_id,
            "workflow_state": p.workflow_state,
            "created_at": api::json::time(p.created_at.and_utc()),
            "updated_at": api::json::time(p.updated_at.and_utc()),
        })).collect::<Vec<_>>(),
        "context_external_tools": tools.iter().map(|t| serde_json::json!({
            "id": t.id,
            "name": t.name,
            "description": t.description,
            "url": t.url,
            "domain": t.domain,
            "workflow_state": t.workflow_state,
            "lti_version": t.lti_version,
            "created_at": opt_iso(t.created_at),
            "updated_at": opt_iso(t.updated_at),
        })).collect::<Vec<_>>(),
        "notice_handlers": handlers.iter().map(|h| serde_json::json!({
            "id": h.id,
            "context_external_tool_id": h.context_external_tool_id,
            "notice_type": h.notice_type,
            "url": h.url,
            "max_batch_size": h.max_batch_size,
            "workflow_state": h.workflow_state,
            "created_at": api::json::time(h.created_at.and_utc()),
            "updated_at": api::json::time(h.updated_at.and_utc()),
        })).collect::<Vec<_>>(),
        "assets": assets.iter().map(|a| serde_json::json!({
            "id": a.id,
            "attachment_id": a.attachment_id,
            "submission_attempt": a.submission_attempt,
            "uuid": a.uuid,
            "created_at": api::json::time(a.created_at.and_utc()),
            "updated_at": api::json::time(a.updated_at.and_utc()),
            "attachment_name": a.attachment_display_name,
        })).collect::<Vec<_>>(),
        "asset_reports": reports.iter().map(|r| {
            let ext: serde_json::Value = serde_json::from_str(&r.extensions_json).unwrap_or(serde_json::json!({}));
            serde_json::json!({
                "id": r.id,
                "lti_asset_id": r.lti_asset_id,
                "lti_asset_processor_id": r.lti_asset_processor_id,
                "processing_progress": r.processing_progress,
                "report_type": r.report_type,
                "title": r.title,
                "result": r.result,
                "comment": r.comment,
                "indication_color": r.indication_color,
                "indication_alt": r.indication_alt,
                "error_code": r.error_code,
                "priority": r.priority,
                "created_at": api::json::time(r.created_at.and_utc()),
                "updated_at": api::json::time(r.updated_at.and_utc()),
                "extensions": ext,
                "timestamp": api::json::time(r.timestamp.and_utc()),
                "workflow_state": r.workflow_state,
                "visible_to_owner": r.visible_to_owner,
            })
        }).collect::<Vec<_>>(),
    });
    Ok(call.json(body))
}

async fn ap_bulk_resubmit_action(call: Call) -> Result<Response, Fallback> {
    if let Some(res) = crate::routes::sis_jobs::require_site_admin_permission(&call, "update").await? {
        return Ok(res);
    }
    let raw_asg = call.params.get("assignment_id").filter(|s| !s.trim().is_empty());
    let raw_course = call.params.get("course_id").filter(|s| !s.trim().is_empty());
    let raw_tool = call.params.get("tool_id").filter(|s| !s.trim().is_empty());
    let tool_id = match raw_tool {
        Some(t) => Some(parse_ap_id(&call, t).await?),
        None => None,
    };
    let pool = call.ctx.app.db.default_pool();
    let (asg_id, course_id) = if let Some(a) = raw_asg {
        let aid = parse_ap_id(&call, a).await?;
        let Some(row) = canvas_db::misc_rows::find_ap_assignment(pool, aid).await? else {
            return Ok(call.error(ApiError::NotFound));
        };
        if row.submission_types.as_deref() == Some("discussion_topic") {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                serde_json::json!({
                    "error": "Invalid assignment, for discussions use bulk_resubmit for discussions"
                }),
            )));
        }
        (Some(aid), None)
    } else if let Some(c) = raw_course {
        let cid = parse_ap_id(&call, c).await?;
        if !canvas_db::misc_rows::ap_course_exists(pool, cid).await? {
            return Ok(call.error(ApiError::NotFound));
        }
        (None, Some(cid))
    } else {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            serde_json::json!({ "error": "assignment_id or course_id is required" }),
        )));
    };
    crate::time_parse::param_try_parse(&call.ctx, call.params.get("after_time")).await?;
    if canvas_db::misc_rows::ap_bulk_resubmit_has_work(pool, asg_id, course_id, tool_id).await? {
        return Err(Fallback("asset_processor bulk_resubmit has active submissions to notify"));
    }
    Ok(enqueued_fixer(&call, "AssetProcessorNoticeResubmission"))
}

async fn ap_bulk_resubmit_discussion_action(call: Call) -> Result<Response, Fallback> {
    if let Some(res) = crate::routes::sis_jobs::require_site_admin_permission(&call, "update").await? {
        return Ok(res);
    }
    let raw_dt = call.params.get("discussion_topic_id").filter(|s| !s.trim().is_empty());
    let raw_course = call.params.get("course_id").filter(|s| !s.trim().is_empty());
    let raw_tool = call.params.get("tool_id").filter(|s| !s.trim().is_empty());
    let tool_id = match raw_tool {
        Some(t) => Some(parse_ap_id(&call, t).await?),
        None => None,
    };
    let pool = call.ctx.app.db.default_pool();
    let (dt_id, course_id) = if let Some(d) = raw_dt {
        let did = parse_ap_id(&call, d).await?;
        let Some((_, assignment_id)) = canvas_db::misc_rows::ap_discussion_topic_info(pool, did).await? else {
            return Ok(call.error(ApiError::NotFound));
        };
        if assignment_id.is_none() {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                serde_json::json!({ "error": "Invalid discussion" }),
            )));
        }
        (Some(did), None)
    } else if let Some(c) = raw_course {
        let cid = parse_ap_id(&call, c).await?;
        if !canvas_db::misc_rows::ap_course_exists(pool, cid).await? {
            return Ok(call.error(ApiError::NotFound));
        }
        (None, Some(cid))
    } else {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            serde_json::json!({ "error": "discussion_topic_id or course_id is required" }),
        )));
    };
    crate::time_parse::param_try_parse(&call.ctx, call.params.get("after_time")).await?;
    if canvas_db::misc_rows::ap_discussion_bulk_resubmit_has_work(pool, dt_id, course_id, tool_id).await? {
        return Err(Fallback("asset_processor_discussion bulk_resubmit has entries to notify"));
    }
    Ok(enqueued_fixer(&call, "AssetProcessorDiscussionNoticeResubmission"))
}
