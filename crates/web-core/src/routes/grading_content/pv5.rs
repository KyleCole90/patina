//! The part of `routes::grading_content::pv5` other areas use; the rest is in
//! rust/crates/web-assignments/src/routes/grading_content/pv5.rs.

use serde_json::json;
use crate::api;
use crate::api::{Call, Fallback};
use crate::canvas_http;
use crate::canvas_http::HttpError;

/// `PageViews::Configuration.configured?` and its `uri`: config/pv5.yml's
/// section for the Rails env, read once.
pub fn config(test_mode: bool) -> &'static Option<Result<String, String>> {
    static CFG: std::sync::OnceLock<Option<Result<String, String>>> = std::sync::OnceLock::new();
    CFG.get_or_init(|| {
        let root = std::env::var("CANVAS_ROOT").unwrap_or_else(|_| ".".into());
        let text = std::fs::read_to_string(std::path::Path::new(&root).join("config/pv5.yml")).ok()?;
        let doc = yaml_rust2::YamlLoader::load_from_str(&text).ok()?.into_iter().next()?;
        let env = crate::dynamic_settings::rails_env(test_mode);
        let section = &doc[env.as_str()];
        // `present?`: a non-empty hash
        let yaml_rust2::Yaml::Hash(h) = section else { return None };
        if h.is_empty() {
            return None;
        }
        // `regions[region]` needs a region; Canvas has none here, so `uri`
        Some(match &section["uri"] {
            yaml_rust2::Yaml::String(s) if base_of(s).is_some() => Ok(s.clone()),
            yaml_rust2::Yaml::String(s) => Err(format!("Invalid URI in pv5 config: bad URI (is not URI?): {s:?}")),
            _ => Err("Invalid URI in pv5 config: bad URI (is not URI?): nil".into()),
        })
    })
}

/// `scheme://authority` of `uri`, for `URI#merge` with an absolute path.
pub fn base_of(uri: &str) -> Option<String> {
    let (scheme, rest) = uri.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next().filter(|a| !a.is_empty())?;
    matches!(scheme, "http" | "https").then(|| format!("{scheme}://{authority}"))
}

pub async fn headers_for_user(call: &Call, me: i64) -> Result<Vec<(&'static str, String)>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let base = crate::session_sync::global_base(pool).await.map_err(api::raised::db_err)?;
    let uuid = canvas_db::users_rows::user_uuid(pool, me).await.map_err(api::raised::db_err)?;
    let now = call.ctx.clock.now().timestamp();
    let payload = json!({
        "sub": base + me,
        "user_uuid": uuid,
        "domain": super::super::modules::default_host(&call.ctx),
        "iss": "Canvas",
        "aud": ["Instructure"],
        "exp": now + 3600,
        "nbf": now - 30,
        "iat": now,
        "jti": crate::page::services_jwt::random_uuid_v4(),
    });
    let jwt = crate::page::services_jwt::sign_unencrypted(pool, call.ctx.app.test_mode, &payload).await?;
    let request_id = call.ctx.request_context.as_ref().map(|r| r.id()).unwrap_or_default();
    Ok(vec![("Authorization", format!("Bearer {jwt}")), ("X-Request-Context-Id", request_id)])
}

/// The Ruby exception `CanvasHttp.request` or `Net::HTTP` raises for `err`.
pub fn http_raised(err: &HttpError, url: &str) -> (&'static str, String) {
    let host = canvas_http::host(url).unwrap_or_default();
    let port = url
        .split_once("://")
        .and_then(|(_, r)| r.split(['/', '?', '#']).next())
        .and_then(|a| a.rsplit_once(':'))
        .and_then(|(_, p)| p.parse::<u16>().ok())
        .unwrap_or(if url.starts_with("https://") { 443 } else { 80 });
    match err {
        HttpError::Url => ("URI::InvalidURIError", format!("bad URI (is not URI?): {url:?}")),
        HttpError::Unresolvable => ("CanvasHttp::UnresolvableUriError", format!("{host} cannot be resolved to any address")),
        HttpError::Insecure => ("CanvasHttp::InsecureUriError", "CanvasHttp::InsecureUriError".into()),
        HttpError::CircuitOpen => ("CanvasHttp::CircuitBreakerError", "CanvasHttp::CircuitBreakerError".into()),
        HttpError::TooManyRedirects => ("CanvasHttp::TooManyRedirectsError", "CanvasHttp::TooManyRedirectsError".into()),
        HttpError::OpenTimeout => ("Net::OpenTimeout", format!("Failed to open TCP connection to {host}:{port} (execution expired)")),
        HttpError::ReadTimeout => ("Net::ReadTimeout", "Net::ReadTimeout with #<TCPSocket:(closed)>".into()),
        HttpError::Io(m) if m.contains("Connection refused") => (
            "Errno::ECONNREFUSED",
            format!("Failed to open TCP connection to {host}:{port} (Connection refused - connect(2) for \"{host}\" port {port})"),
        ),
        HttpError::Io(m) if m.contains("Connection reset") => ("Errno::ECONNRESET", "Connection reset by peer".into()),
        HttpError::Io(m) => ("SystemCallError", m.clone()),
    }
}
