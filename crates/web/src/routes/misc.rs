//! Small controllers no route group owns: `LegalInformationController`,
//! `EquationImagesController` and `DiscoveryPagesApiController#show`.

use axum::Router;
use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;

use crate::AppState;
use crate::api::{self, Call, Fallback};
use crate::routes::auth::login_redirect::cache_buster;
use crate::routes::ported;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/terms_of_use", ported(get(terms_of_use)))
        .route("/privacy_policy", ported(get(privacy_policy)))
        .route("/equation_images/{*id}", ported(get(equation_image)))
        .route("/api/v1/discovery_pages", ported(get(discovery_page)))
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
        Ok(cache_buster(xhr, found_bytes(&url)))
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
        .map_err(|_| Fallback("mathman consul error"))?
        .ok_or_else(|| Fallback::raised("MathMan::InvalidConfigurationError", "MathMan::InvalidConfigurationError".into()))?;
    // `Addressable::URI.parse(url)`, path ending in `/`, joined with "svg"
    let (pre, query) = base.split_once('?').map_or((base.as_str(), None), |(a, b)| (a, Some(b)));
    if query.is_some() || pre.contains('#') {
        return Err(Fallback("mathman base_url with a query"));
    }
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
    fn escapes_like_the_rfc2396_parser() {
        assert_eq!(uri_escape("x^2 + \\frac{1}{2}"), "x%5E2%20+%20%5Cfrac%7B1%7D%7B2%7D");
        assert_eq!(percent_decode("a%20b%2"), Some("a b%2".into()));
        assert_eq!(percent_decode("%5Cfrac"), Some("\\frac".into()));
    }
}

/// `DiscoveryPagesApiController#show`: the domain root account's
/// `settings[:discovery_page]`, after `require_root_account_management`.
async fn discovery_page(State(app): State<AppState>, req: Request) -> Response {
    use canvas_core::yaml::Value as Y;
    use canvas_policy::enrollment_facts::GroupScope;
    use canvas_policy::ids::{AccountId, UserId};
    use serde_json::{Map, Value, json};
    api::serve(app, req, |call| async move {
        if let Some(res) = crate::routes::sis_jobs::require_user(&call)? {
            return Ok(res);
        }
        let root = call.ctx.domain_root_account.id;
        let me = call.ctx.user_id().ok_or(Fallback("discovery pages without a user id"))?;
        let scope = GroupScope { users: vec![UserId(me)], accounts: vec![AccountId(root)], ..Default::default() };
        let mut perm = crate::routes::courses::Perm::load(&call, &scope).await?;
        let can = perm
            .ask(|p| p.grants(p.account(AccountId(root)), Some(UserId(me)), "manage_account_settings"))
            .await?;
        if !can {
            return Ok(crate::routes::courses::unauthorized(&call));
        }
        let pool = call.ctx.app.db.default_pool();
        let text = canvas_db::notify_store::account_settings(pool, root).await?;
        let settings = match text.as_deref() {
            Some(t) => api::raised::yaml(t)?,
            None => Y::Nil,
        };
        let stored = match &settings {
            Y::Nil => None,
            Y::Hash(entries) => entries.iter().find(|(k, _)| matches!(k, Y::Symbol(s) if s == "discovery_page")).map(|(_, v)| v),
            _ => return Err(Fallback("account settings that aren't a Hash")),
        };
        // `.presence || {}`, then `page[:primary] ||= []` and the like
        let mut page = Map::new();
        match stored {
            None | Some(Y::Nil) => {}
            Some(Y::Hash(entries)) => {
                for (k, v) in entries {
                    let Y::Symbol(k) = k else {
                        return Err(Fallback("discovery_page key that isn't a Symbol"));
                    };
                    page.insert(k.clone(), api::raised::yaml_json_utc(v)?);
                }
            }
            Some(_) => return Err(Fallback("discovery_page that isn't a Hash")),
        }
        for key in ["primary", "secondary"] {
            if page.get(key).is_none_or(|v| v.is_null() || v == &Value::Bool(false)) {
                page.insert(key.into(), json!([]));
            }
        }
        // `discovery_page_active?`: `settings.dig(:discovery_page, :active) == true`
        let active = page.get("active") == Some(&Value::Bool(true));
        page.insert("active".into(), Value::Bool(active));
        Ok(call.json(json!({ "discovery_page": page })))
    })
    .await
}
