//! The safe files domain: `safer_domain_available?`, `safe_domain_file_url`
//! (the redirect with an `sf_verifier`) and `AccessVerifier.validate` as the
//! test environment runs it.
//!
//! Test mode only. `AccessVerifier.generate` adds a `jti` while
//! `safe_files_jti` is on, and `validate` raises `JtiReused` unless
//! `Rails.cache.delete("sf_verifier:<jti>")` finds it; the test cache is a
//! `:null_store`, so every unexpired verifier with a `jti` is ignored and the
//! request runs as whoever is logged in.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use canvas_db::files_store::{self as fdb, AttachmentRow};
use hmac::{Hmac, Mac};
use serde_json::{Map, Value, json};
use sha2::Sha512;

use crate::api::{Call, Fallback};
use crate::Source;

/// `HostUrl.file_host` in test mode: `X-Canvas-Test-Host` (reset with every
/// request), else the `test:` domain from `config/domain.yml`.
pub(super) fn file_host(call: &Call) -> String {
    call.ctx.test_host.clone().unwrap_or_else(super::default_canvas_host)
}

/// `request.host_with_port`.
pub(super) fn request_host(call: &Call) -> &str {
    call.origin
        .strip_prefix("https://")
        .or_else(|| call.origin.strip_prefix("http://"))
        .unwrap_or(&call.origin)
}

/// `safer_domain_available?`: the host to redirect to, when it isn't this one.
pub(super) fn safer_domain(call: &Call, account_files_domain: Option<&str>) -> Result<Option<String>, Fallback> {
    if !call.ctx.app.test_mode {
        return Err(Fallback("safer files domain outside test mode"));
    }
    if account_files_domain.is_some_and(|d| !d.is_empty()) {
        return Err(Fallback("account files_domain"));
    }
    let host = file_host(call);
    Ok((!request_host(call).eq_ignore_ascii_case(&host)).then_some(host))
}

/// Outcome of `check_file_access_flags` for `sf_verifier`.
pub(super) enum SfCheck {
    /// No verifier, or Rails ignores it (`InvalidVerifier` / `JtiReused`).
    Ignore { fallback_url: Option<String> },
}

/// `AccessVerifier.validate` before `check_file_access_flags` acts on it:
/// handles invalid/expired/reused JTI verifiers in test mode.
pub(super) fn check_sf_verifier(call: &Call) -> Result<SfCheck, Fallback> {
    let Some(token) = call.params.get("sf_verifier").filter(|t| !t.is_empty()) else {
        return Ok(SfCheck::Ignore { fallback_url: None });
    };
    if !call.ctx.app.test_mode {
        return Err(Fallback("safe files verifier"));
    }
    let key = crate::page::assets::get().map_err(Fallback)?.jwt_key.as_str();
    let Some(claims) = crate::file_store::decode_jwt(token, &[key.to_string()], i64::MIN) else {
        // Invalid/unparseable verifier is ignored by `check_file_access_flags`
        return Ok(SfCheck::Ignore { fallback_url: None });
    };
    let fallback_url = claims
        .get("fallback_url")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let now = call.ctx.clock.now().timestamp();
    if claims.get("exp").and_then(Value::as_i64).is_some_and(|e| e < now) {
        // In test mode with no separate `files_domain`, `HostUrl.is_file_host?` is false
        // (`safer_host == default_host`), so `check_file_access_flags` ignores TokenExpired.
        return Ok(SfCheck::Ignore { fallback_url: None });
    }
    if claims.get("jti").is_none_or(|j| j.is_null() || j.as_str() == Some("")) {
        return Err(Fallback("safe files verifier without jti"));
    }
    // Under `:null_store` cache in test mode, `AccessVerifier.validate` raises `JtiReused`
    // and leaves `@access_verifier` empty (no `fallback_url` forwarded).
    let _ = fallback_url;
    Ok(SfCheck::Ignore { fallback_url: None })
}

/// `InstFS.authenticated_url(attachment, options)` when `InstFS.app_host` and
/// `InstFS.jwt_secret` are unset (standard test / default credentials), signing
/// the access JWT with `Canvas::Security.jwt_encryption_key`.
pub(super) async fn instfs_authenticated_url(
    call: &Call,
    att: &AttachmentRow,
    instfs_uuid: &str,
    download: bool,
    fullpath: &str,
    sf_fallback_url: Option<&str>,
) -> Result<String, Fallback> {
    if !call.ctx.app.test_mode {
        return Err(Fallback("instfs hosted file download"));
    }
    let pool = call.ctx.app.db.default_pool();
    let base = crate::session_sync::global_base(pool).await?;
    let now = call.ctx.clock.now().timestamp();
    let mut resource = format!("/files/{instfs_uuid}");
    if let Some(dn) = att.display_name.as_deref().or(att.filename.as_deref()) {
        resource.push('/');
        resource.push_str(&encode_unreserved(dn));
    }
    let expires_in: i64 = 86_400; // 1.day (`Attachment#url_ttl`)
    let window = expires_in / 2;
    let iat = (now / window) * window;
    let fallback_url = sf_fallback_url
        .map(str::to_string)
        .unwrap_or_else(|| format!("{}{fullpath}", call.origin));
    let mut claims = Map::new();
    claims.insert("iat".into(), json!(iat));
    let user_gid = call.ctx.login.as_ref().map(|l| (base + l.user.id).to_string());
    claims.insert("user_id".into(), user_gid.map_or(Value::Null, Value::String));
    claims.insert("resource".into(), json!(resource));
    claims.insert("host".into(), json!(request_host(call)));
    claims.insert("jti".into(), json!(crate::page::uuid_v4()));
    claims.insert("fallback_url".into(), json!(fallback_url));
    if let Some(login) = &call.ctx.login {
        if let Some(real) = &login.real
            && real.user.id != login.user.id
        {
            // FileAuthenticator: user = real_user, acting_as = current_user
            claims.insert("user_id".into(), json!((base + real.user.id).to_string()));
            claims.insert("acting_as_user_id".into(), json!((base + login.user.id).to_string()));
        }
    }
    claims.insert("exp".into(), json!(iat + expires_in));
    let key = &crate::page::assets::get().map_err(Fallback)?.jwt_key;
    let token = hs512(&Value::Object(claims), key);
    let query = if download {
        format!("download=1&token={}", cgi_escape(&token))
    } else {
        format!("token={}", cgi_escape(&token))
    };
    Ok(format!("{}{resource}?{query}", call.origin))
}

/// `Addressable::URI.encode_component(s, Addressable::URI::CharacterClasses::UNRESERVED)`.
fn encode_unreserved(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// What `safe_domain_file_url` needs beyond the request.
pub(super) struct SafeUrl<'a> {
    pub att: &'a AttachmentRow,
    /// `@access_allowed` when the verifier is made (`None`: no `authorization:`, so nil).
    pub permission: Option<&'a [&'a str]>,
    /// `fallback_url:`, else `request.url`.
    pub fallback: Option<String>,
    pub download: bool,
    pub return_url: Option<String>,
    /// `@context` when it is the attachment's own relative context.
    pub relative: Option<(&'static str, i64)>,
    /// `request.url`'s path and query.
    pub fullpath: &'a str,
    pub host: &'a str,
    /// Whether the caller forwards `params[:verifier]` (`render_attachment`'s
    /// inline redirect does not; `send_stored_file` and `show.html.erb`'s iframe do).
    pub include_verifier: bool,
}

/// `ApplicationController#safe_domain_file_url` with
/// `generate_access_verifier`'s claims.
pub(super) async fn safe_domain_file_url(call: &Call, u: SafeUrl<'_>) -> Result<String, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    if canvas_db::page_env_store::has_dynamic_settings_override(pool, "private").await? {
        return Err(Fallback("attachment_specific_file_domain setting"));
    }
    let now = call.ctx.clock.now().timestamp();
    let scheme = call.origin.split("://").next().unwrap_or("http");
    let mut fallback_url = u.fallback.clone().unwrap_or_else(|| format!("{}{}", call.origin, u.fullpath));
    let has_query = fallback_url.split_once('?').is_some_and(|(_, q)| !q.is_empty());
    fallback_url.push_str(if has_query { "&" } else { "?" });
    fallback_url.push_str(&format!("fallback_ts={now}"));

    let mut claims = Map::new();
    if let Some(login) = &call.ctx.login {
        if !matches!(login.source, Source::Session) {
            return Err(Fallback("safe files verifier with a token"));
        }
        let base = crate::session_sync::global_base(pool).await?;
        claims.insert("user_id".into(), json!((base + login.user.id).to_string()));
        if let Some(real) = &login.real
            && real.user.id != login.user.id
        {
            claims.insert("real_user_id".into(), json!((base + real.user.id).to_string()));
        }
    }
    claims.insert("attachment_id".into(), json!(u.att.id.to_string()));
    claims.insert("permission".into(), json!(u.permission));
    claims.insert("root_account_id".into(), json!(call.ctx.domain_root_account.id.to_string()));
    claims.insert("oauth_host".into(), json!(request_host(call)));
    claims.insert("return_url".into(), json!(u.return_url));
    claims.insert("fallback_url".into(), json!(fallback_url));
    if safe_files_jti(call).await? {
        claims.insert("jti".into(), json!(crate::page::uuid_v4()));
    }
    claims.insert("exp".into(), json!(now + 5 * 60));
    let key = &crate::page::assets::get().map_err(Fallback)?.jwt_key;
    let token = hs512(&Value::Object(claims), key);

    let mut opts: Vec<(&str, String)> = vec![];
    if u.include_verifier
        && let Some(v) = call.params.get("verifier").filter(|v| !v.is_empty())
    {
        opts.push(("verifier", v.to_string()));
    }
    opts.push(("sf_verifier", token));
    opts.push(if u.download { ("download_frd", "1".into()) } else { ("inline", "1".into()) });
    if let Some(l) = call.params.get("location") {
        opts.push(("location", l.to_string()));
    }
    let path = match u.relative {
        Some((kind, id)) => {
            if !u.download {
                opts.push(("download", "1".into()));
            }
            let folder = attachment_folder_path(pool, u.att).await?;
            let display = u.att.display_name.as_deref().unwrap_or_default();
            format!("/{kind}/{id}/files/{}/{}", u.att.id, escape_path(&format!("{folder}/{display}")))
        }
        None => format!("/files/{}/download", u.att.id),
    };
    opts.sort_by(|a, b| a.0.cmp(b.0));
    let query: Vec<String> = opts.iter().map(|(k, v)| format!("{k}={}", cgi_escape(v))).collect();
    Ok(format!("{scheme}://{}{path}?{}", u.host, query.join("&")))
}

/// `Attachment#folder_path`: `folder.full_name`, else root folder name for the context.
async fn attachment_folder_path(pool: &canvas_db::PgPool, att: &AttachmentRow) -> Result<String, Fallback> {
    if let Some(f) = att.folder_id
        && let Some(name) = fdb::folder_by_id(pool, f).await?.and_then(|f| f.full_name)
    {
        return Ok(name);
    }
    Ok(match att.context_type.as_deref() {
        Some(ct @ ("Course" | "Group" | "User" | "Account")) => fdb::root_folder_name(ct).to_string(),
        _ => String::new(),
    })
}

/// `matches_full_display_path?(path) || matches_full_path?(path)`.
pub(super) async fn matches_path(pool: &canvas_db::PgPool, att: &AttachmentRow, path: &str) -> Result<bool, Fallback> {
    let folder = attachment_folder_path(pool, att).await?;
    let same = |p: String| {
        let un = unescape(&p);
        p == path || un.as_deref() == Some(path) || p.eq_ignore_ascii_case(path) || un.is_some_and(|u| u.eq_ignore_ascii_case(path))
    };
    let display = att.display_name.as_deref().unwrap_or_default();
    let fname = att.filename.as_deref().unwrap_or_default();
    Ok(same(format!("{folder}/{display}")) || same(format!("{folder}/{fname}")))
}

/// `URI::DEFAULT_PARSER.unescape`; `None` when it isn't UTF-8.
fn unescape(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).ok()?, 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8(out).ok()
}

async fn safe_files_jti(call: &Call) -> Result<bool, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let site_admin = crate::site_admin::id(&call.ctx).await?;
    let env = canvas_flags::Env {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: call.ctx.app.test_mode,
    };
    let Some(target) = canvas_flags::Target::load(&env, canvas_db::feature_flags::ContextRef::Account(site_admin))
        .await
        .map_err(crate::api::raised::db_err)?
    else {
        return Ok(false);
    };
    env.feature_enabled(&target, "safe_files_jti").await.map_err(crate::api::raised::db_err)
}

/// `Canvas::Security.create_jwt(claims, nil, key, :HS512)`, the body as
/// ActiveSupport encodes it (`<`, `>`, `&` escaped).
pub(crate) fn hs512(claims: &Value, key: &str) -> String {
    sign_hs512(claims, key.as_bytes())
}

pub(super) fn sign_hs512(claims: &Value, key: &[u8]) -> String {
    let body = claims
        .to_string()
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('&', "\\u0026")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029");
    let signing = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(br#"{"typ":"JWT","alg":"HS512"}"#),
        URL_SAFE_NO_PAD.encode(body)
    );
    let mut mac = Hmac::<Sha512>::new_from_slice(key).expect("any key length");
    mac.update(signing.as_bytes());
    format!("{signing}.{}", URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes()))
}

/// `URI::DEFAULT_PARSER.escape(path, FILE_PATH_ESCAPE_PATTERN)`: all but
/// `URI::PATTERN::UNRESERVED` (`A-Za-z0-9\-_.!~*'()`) and `/`.
fn escape_path(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()/".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `CGI.escape`, as `Hash#to_query` escapes values.
fn cgi_escape(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b' ' => out.push('+'),
            b if b.is_ascii_alphanumeric() || b"-._~".contains(&b) => out.push(b as char),
            b => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_like_ruby() {
        assert_eq!(escape_path("course files/my file+(1).txt"), "course%20files/my%20file%2B(1).txt");
        assert_eq!(escape_path("course files/test my file? hai!&.png"), "course%20files/test%20my%20file%3F%20hai!%26.png");
        assert_eq!(cgi_escape("a b&c/d"), "a+b%26c%2Fd");
    }

    #[test]
    fn jwt_body_escapes_ampersands() {
        let t = hs512(&json!({"fallback_url": "http://x/?a=1&b=2"}), "k");
        let body = t.split('.').nth(1).unwrap();
        let raw = String::from_utf8(URL_SAFE_NO_PAD.decode(body).unwrap()).unwrap();
        assert_eq!(raw, "{\"fallback_url\":\"http://x/?a=1\\u0026b=2\"}");
    }
}
