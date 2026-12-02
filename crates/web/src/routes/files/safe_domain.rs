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

/// `AccessVerifier.validate` before `check_file_access_flags` acts on it:
/// `Ok` when Rails ignores the verifier, a fallback for the cases that would
/// log the verifier's user in or redirect.
pub(super) fn check_sf_verifier(call: &Call) -> Result<(), Fallback> {
    let Some(token) = call.params.get("sf_verifier").filter(|t| !t.is_empty()) else {
        return Ok(());
    };
    if !call.ctx.app.test_mode {
        return Err(Fallback("safe files verifier"));
    }
    let key = crate::page::assets::get().map_err(Fallback)?.jwt_key.as_str();
    // signed with a previous key, or not a JWT
    let claims = crate::file_store::decode_jwt(token, &[key.to_string()], i64::MIN)
        .ok_or(Fallback("safe files verifier signature"))?;
    let now = call.ctx.clock.now().timestamp();
    if claims.get("exp").and_then(Value::as_i64).is_some_and(|e| e < now) {
        return Err(Fallback("safe files verifier expired"));
    }
    if claims.get("jti").is_none_or(|j| j.is_null() || j.as_str() == Some("")) {
        return Err(Fallback("safe files verifier without jti"));
    }
    Ok(())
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
    if let Some(v) = call.params.get("verifier").filter(|v| !v.is_empty()) {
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
            let folder = match u.att.folder_id {
                Some(f) => fdb::folder_by_id(pool, f).await?.and_then(|f| f.full_name),
                None => None,
            }
            .ok_or(Fallback("safe domain url without a folder"))?;
            let display = u.att.display_name.as_deref().unwrap_or_default();
            format!("/{kind}/{id}/files/{}/{}", u.att.id, escape_path(&format!("{folder}/{display}")))
        }
        None => format!("/files/{}/download", u.att.id),
    };
    opts.sort_by(|a, b| a.0.cmp(b.0));
    let query: Vec<String> = opts.iter().map(|(k, v)| format!("{k}={}", cgi_escape(v))).collect();
    Ok(format!("{scheme}://{}{path}?{}", u.host, query.join("&")))
}

/// `matches_full_display_path?(path) || matches_full_path?(path)`.
pub(super) async fn matches_path(pool: &canvas_db::PgPool, att: &AttachmentRow, path: &str) -> Result<bool, Fallback> {
    let folder = match att.folder_id {
        Some(f) => fdb::folder_by_id(pool, f).await?.and_then(|f| f.full_name),
        None => None,
    }
    .ok_or(Fallback("show_relative without a folder"))?;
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
    let site_admin = canvas_db::accounts::special(pool, "site_admin").await?.ok_or(Fallback("no site admin"))?.id;
    let env = canvas_flags::Env {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: call.ctx.app.test_mode,
    };
    let target = canvas_flags::Target::load(&env, canvas_db::feature_flags::ContextRef::Account(site_admin))
        .await
        .map_err(|_| Fallback("safe_files_jti flag"))?
        .ok_or(Fallback("no site admin"))?;
    env.feature_enabled(&target, "safe_files_jti").await.map_err(|_| Fallback("safe_files_jti flag"))
}

/// `Canvas::Security.create_jwt(claims, nil, key, :HS512)`, the body as
/// ActiveSupport encodes it (`<`, `>`, `&` escaped).
fn hs512(claims: &Value, key: &str) -> String {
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
    let mut mac = Hmac::<Sha512>::new_from_slice(key.as_bytes()).expect("any key length");
    mac.update(signing.as_bytes());
    format!("{signing}.{}", URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes()))
}

/// `URI::DEFAULT_PARSER.escape(path, FILE_PATH_ESCAPE_PATTERN)`: all but
/// unreserved characters and `/`.
fn escape_path(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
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
        assert_eq!(escape_path("course files/my file+(1).txt"), "course%20files/my%20file%2B%281%29.txt");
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
