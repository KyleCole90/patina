//! Diigo::Connection and BookmarkService#bookmark_search.

use base64::Engine;
use canvas_db::users_rows as db;
use serde_json::{Value, json};

use crate::after_write::RubyError;
use crate::api::{self, Call, Fallback, params::cgi_escape};

async fn bookmarks(call: &Call, name: &str, password: &str) -> Result<Result<Value, RubyError>, Fallback> {
    let setting = canvas_db::accounts_ext_rows::find_plugin_setting(call.ctx.app.db.default_pool(), "diigo").await?;
    let settings = canvas_policy::facts::Settings::parse(setting.as_ref().and_then(|s| s.settings.as_deref()));
    let Some(key) = settings.str("api_key") else {
        return Ok(Err(RubyError { class: "TypeError", message: "no implicit conversion of nil into String".into() }));
    };
    let mut url = format!("https://www.diigo.com/api/v2/bookmarks?key={}&user={}", cgi_escape(key), cgi_escape(name));
    let auth = format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{name}:{password}")));
    for _ in 0..3 {
        let response = match crate::canvas_http::service_request("GET", &url, &[("Authorization", &auth)], &[]).await {
            Ok(response) => response,
            Err(e) => {
                let (class, message) = crate::canvas_http::ruby_error(&e, &url);
                return Ok(Err(RubyError { class, message }));
            }
        };
        match response.status {
            200..=299 => return Ok(api::json::ruby_parse(&response.body)),
            300..=399 => {
                // Never carry the user's password to a different origin.
                let Some(target) = response.header("location").filter(|s| s.starts_with("https://www.diigo.com/")) else {
                    break;
                };
                url = target.to_string();
            }
            status => {
                let class = if status >= 500 { "Net::HTTPFatalError" } else { "Net::HTTPClientException" };
                let reason = axum::http::StatusCode::from_u16(status).ok().and_then(|s| s.canonical_reason()).unwrap_or("");
                return Ok(Err(RubyError { class, message: format!("{status} \"{reason}\"") }));
            }
        }
    }
    Ok(Err(RubyError { class: "Diigo::TooManyRedirectsError", message: "Diigo::TooManyRedirectsError".into() }))
}

pub(super) async fn register(
    call: &Call, user: i64, parts: &axum::http::request::Parts,
) -> Result<Option<Value>, Fallback> {
    let name = call.params.get("user_service[user_name]").unwrap_or_default();
    let password = call.params.get("user_service[password]");
    if let Err(error) = bookmarks(call, name, password.unwrap_or_default()).await? {
        use canvas_core::yaml::Value as Y;
        api::error_report::capture_with_context(&call.ctx, parts, "user_service", &error.message,
            vec![(Y::Str("type".into()), Y::Str("user_service".into()))], vec![], None).await?;
        return Ok(None);
    }
    let encrypted = password.map(|secret| {
        let key = call.ctx.app.encryption_keys.first().map(String::as_str).unwrap_or_default();
        canvas_core::security::encrypt_password(secret, "instructure_user_service", key, crate::routes::auth::crypto::random_bytes())
    });
    let service = db::ServiceRegistration {
        service: "diigo", protocol: "http-auth", domain: "diigo.com", kind: "BookmarkService",
        external_id: name, name, token: None, secret: None, password: encrypted,
    };
    let attrs = db::register_service(call.ctx.app.db.default_pool(), user, service, call.ctx.clock.now_naive())
        .await.map_err(Fallback::after_write)?;
    let attrs: Value = serde_json::from_str(&attrs).map_err(Fallback::after_write)?;
    Ok(Some(json!({"user_service": attrs})))
}

pub(super) async fn search(call: &Call, user: i64, kind: &str) -> Result<Value, Fallback> {
    let Some((name, encrypted, salt)) = db::bookmark_credentials(call.ctx.app.db.default_pool(), user, kind).await? else {
        return Ok(Value::Null);
    };
    if kind != "diigo" {
        return Err(Fallback::raised("RuntimeError", format!("Unknown bookmark service: {kind}")));
    }
    let password = encrypted.zip(salt).and_then(|(value, salt)| {
        canvas_core::security::decrypt_password(&value, &salt, "instructure_user_service", &call.ctx.app.encryption_keys)
    }).unwrap_or_default();
    let data = bookmarks(call, name.as_deref().unwrap_or_default(), &password).await?.map_err(api::raised::before_write)?;
    let mut out = Vec::new();
    if let Some(items) = data.as_array().filter(|items| items.first().is_some_and(Value::is_object)) {
        for item in items {
            let Some(tags) = item["tags"].as_str() else {
                return Err(Fallback::no_method_on("split", &api::Param::from_json(item["tags"].clone())));
            };
            let tags = tags.trim_end_matches(|c: char| c.is_ascii_whitespace())
                .split(|c: char| c.is_ascii_whitespace()).collect::<Vec<_>>().join(",");
            out.push(json!({"title": item["title"], "url": item["url"], "description": item["desc"], "tags": tags}));
        }
    }
    Ok(Value::Array(out))
}
