//! HostUrl, AccessVerifier and InstFS signed file URLs.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use canvas_db::files_store::{self as fdb, AttachmentRow};
use hmac::{Hmac, Mac};
use serde_json::{Map, Value, json};
use sha2::Sha512;

use crate::Source;
use crate::api::{Call, Fallback};

/// `HostUrl.file_host` in test mode: `X-Canvas-Test-Host` (reset with every
/// request), else the `test:` domain from `config/domain.yml`.
pub(super) fn file_host(call: &Call) -> String {
    let (domain, files) = crate::routes::context_pages::domain_config(call.ctx.app.test_mode);
    call.ctx
        .test_host
        .clone()
        .or_else(|| files.clone())
        .or_else(|| domain.clone())
        .unwrap_or_else(super::default_canvas_host)
}

/// `request.host_with_port`.
pub(super) fn request_host(call: &Call) -> &str {
    call.origin
        .strip_prefix("https://")
        .or_else(|| call.origin.strip_prefix("http://"))
        .unwrap_or(&call.origin)
}

/// `safer_domain_available?`: the host to redirect to, when it isn't this one.
pub(super) fn safer_domain(
    call: &Call,
    _account_files_domain: Option<&str>,
) -> Result<Option<String>, Fallback> {
    // HostUrl.file_host_with_shard uses domain.yml, independent of account settings.
    let host = file_host(call);
    Ok((!request_host(call).eq_ignore_ascii_case(&host)).then_some(host))
}

/// File-only authorization never replaces the login for other models.
#[derive(Default)]
pub(super) struct FileGrant {
    pub user: Option<i64>,
    real_user: Option<i64>,
    oauth_host: Option<String>,
    pub read: bool,
    pub download: bool,
    pub fallback_url: Option<String>,
    pub redirect: Option<String>,
    pub cookie: Option<axum::http::HeaderValue>,
}

impl FileGrant {
    pub(super) async fn permissions<'a>(&self, call: &'a Call, id: i64) -> Result<super::FilePerm<'a>, Fallback> {
        super::FilePerm::load(call, canvas_policy::files_facts::FilesScope {
            attachments: vec![id],
            users: self.user.into_iter().map(canvas_policy::ids::UserId).collect(),
            ..Default::default()
        }).await
    }
}

fn claim_id(v: &Value) -> Option<i64> {
    v.as_str()
        .and_then(|s| s.parse().ok())
        .or_else(|| v.as_i64())
}

fn consume_jti(call: &Call, jti: &str) -> bool {
    // The Rails test server uses :null_store. A cache miss, including an
    // unavailable Redis server, never authorizes a single-use token.
    !call.ctx.app.test_mode
        && crate::routes::auth::redis_client::RedisClient::connect(false)
            .ok()
            .and_then(|mut cache| cache.del(&format!("sf_verifier:{jti}")).ok())
            == Some(1)
}

pub(super) async fn grant(call: &Call, id: i64) -> Result<FileGrant, Fallback> {
    use crate::routes::auth::session_cookie::SessionHash;
    let mut result = FileGrant::default();
    let now = call.ctx.clock.now().timestamp();
    let pool = call.ctx.app.db.default_pool();
    let mut session = SessionHash::from_ctx(&call.ctx);
    let token = call.params.get("sf_verifier").filter(|s| !s.is_empty());
    let active = session.get_i64("file_access_expiration").is_some_and(|exp| exp > now);
    if token.is_none() && !active {
        return Ok(result);
    }
    let base = crate::session_sync::global_base(pool).await?;
    let local = |gid: i64| {
        let id = canvas_core::id::GlobalId(gid);
        (id.shard() == 0 || gid - id.local() == base).then_some(id.local())
    };
    if active {
        result.user = session.get_i64("file_access_user_id").and_then(local);
        result.real_user = session.get_i64("file_access_real_user_id").and_then(local);
        result.oauth_host = session.get_str("file_access_oauth_host");
        if result.user.is_some() {
            session.set_i64("file_access_expiration", now + 3600);
            session.set_str("permissions_key", &crate::page::uuid_v4());
            result.cookie = Some(session.to_set_cookie(&call.ctx.app.cookie_key, now));
        }
    }
    let Some(token) = token else { return Ok(result) };
    let key = &crate::page::assets::get().map_err(Fallback)?.jwt_key;
    let Some(claims) = crate::file_store::decode_jwt(token, std::slice::from_ref(key), i64::MIN)
    else {
        return Ok(result);
    };
    let string = |name: &str| {
        claims
            .get(name)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    if claims["exp"].as_i64().is_some_and(|exp| exp < now) {
        if file_host(call) == request_host(call)
            && file_host(call) != super::default_canvas_host()
            && call.ctx.test_host.is_none()
        {
            result.redirect = string("fallback_url");
        }
        return Ok(result);
    }
    if let Some(jti) = string("jti")
        && !consume_jti(call, &jti)
    {
        return Ok(result);
    }
    let attachment = claim_id(&claims["attachment_id"]).and_then(local);
    if !claims["attachment_id"].is_null() && attachment != Some(id) {
        return Ok(result);
    }
    let user = claim_id(&claims["user_id"]).and_then(local);
    if user.is_none() && (attachment.is_none() || claims["permission"].is_null()) {
        return Ok(result);
    }
    for k in [
        "user_id",
        "real_user_id",
        "developer_key_id",
        "root_account_id",
    ] {
        if claims[k].is_null() {
            continue;
        }
        let Some(value) = claim_id(&claims[k]).and_then(local) else {
            return Ok(result);
        };
        let exists = match k {
            "developer_key_id" => canvas_db::developer_keys::find(pool, value)
                .await?
                .is_some(),
            "root_account_id" => canvas_db::accounts::find(pool, value).await?.is_some(),
            _ => canvas_db::users::find(pool, value).await?.is_some(),
        };
        if !exists {
            return Ok(result);
        }
    }
    if let Some(uid) = user {
        result.user = Some(uid);
        result.redirect = string("return_url");
        for name in [
            "user_id",
            "real_user_id",
            "developer_key_id",
            "root_account_id",
        ] {
            let field = format!("file_access_{name}");
            if let Some(id) = claim_id(&claims[name]) {
                session.set_i64(&field, id);
            } else {
                session.delete(&field);
            }
        }
        result.real_user = claim_id(&claims["real_user_id"]).and_then(local).or(user);
        result.oauth_host = string("oauth_host");
        session.set_i64("file_access_real_user_id", base + result.real_user.unwrap_or(uid));
        if let Some(host) = &result.oauth_host {
            session.set_str("file_access_oauth_host", host);
        } else {
            session.delete("file_access_oauth_host");
        }
        session.set_i64("file_access_expiration", now + 3600);
        session.set_str("permissions_key", &crate::page::uuid_v4());
        result.cookie = Some(session.to_set_cookie(&call.ctx.app.cookie_key, now));
    }
    if safe_files_jti(call).await? && attachment == Some(id) {
        let permission = &claims["permission"];
        let allows = |right: &str| {
            permission.as_str() == Some(right)
                || permission
                    .as_array()
                    .is_some_and(|items| items.iter().any(|s| s.as_str() == Some(right)))
        };
        result.read = allows("read") || permission.as_str() == Some("download");
        result.download = allows("download");
        result.fallback_url = string("fallback_url");
    }
    Ok(result)
}

pub(crate) enum InstFsRequest<'a> {
    File { download: bool },
    Thumbnail { geometry: Option<&'a str> },
}

/// InstFS signs with the first secret during key rotation.
pub(super) fn instfs_config(test: bool) -> Result<(String, Vec<u8>), Fallback> {
    let credentials = crate::vault::credential("inst_fs", test)?.unwrap_or(yaml_rust2::Yaml::Null);
    let host = credentials["app_host"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let key = match credentials["secret"]
        .as_str()
        .and_then(|v| v.split_whitespace().next())
    {
        Some(key) => base64::engine::general_purpose::STANDARD
            .decode(key)
            .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(key))
            .unwrap_or_default(),
        None => crate::page::assets::get()
            .map_err(Fallback)?
            .jwt_key
            .as_bytes()
            .to_vec(),
    };
    Ok((host, key))
}

pub(super) async fn instfs_authenticated_url(
    call: &Call,
    att: &AttachmentRow,
    instfs_uuid: &str,
    request: InstFsRequest<'_>,
    fullpath: &str,
    grant: Option<&FileGrant>,
) -> Result<String, Fallback> {
    signed_instfs_url(call, att, instfs_uuid, request, fullpath, grant, &call.origin).await
}

/// FileAuthenticator returns the service URL directly to GraphQL clients.
/// With no app_host configured it stays relative, unlike an HTTP redirect.
pub(crate) async fn instfs_thumbnail_url(
    call: &Call,
    att: &AttachmentRow,
    instfs_uuid: &str,
    fullpath: &str,
) -> Result<String, Fallback> {
    signed_instfs_url(call, att, instfs_uuid, InstFsRequest::Thumbnail { geometry: None },
        fullpath, None, "").await
}

async fn signed_instfs_url(
    call: &Call,
    att: &AttachmentRow,
    instfs_uuid: &str,
    request: InstFsRequest<'_>,
    fullpath: &str,
    grant: Option<&FileGrant>,
    origin: &str,
) -> Result<String, Fallback> {
    let base = crate::session_sync::global_base(call.ctx.app.db.default_pool()).await?;
    let login = call.ctx.login.as_ref();
    let user = login.map(|l| base + l.real.as_ref().map_or(l.user.id, |r| r.user.id))
        .or_else(|| grant?.real_user.map(|id| base + id));
    let acting = login.map(|l| base + l.user.id).or_else(|| grant?.user.map(|id| base + id)).filter(|id| Some(*id) != user);
    let oauth_host = login.map(|_| request_host(call)).or_else(|| grant?.oauth_host.as_deref());
    let fallback = grant.and_then(|g| g.fallback_url.clone()).unwrap_or_else(|| format!("{}{fullpath}", call.origin));
    let ttl = crate::file_store::url_ttl(call.ctx.app.db.default_pool(), att).await?;
    instfs_url(call.ctx.app.test_mode, att, instfs_uuid, request, call.ctx.clock.now().timestamp(),
        ttl, origin, oauth_host, Some(&fallback), user, acting)
}

pub(crate) fn instfs_url(
    test: bool, att: &AttachmentRow, instfs_uuid: &str, request: InstFsRequest<'_>,
    now: i64, expires_in: i64, origin: &str, oauth_host: Option<&str>, fallback_url: Option<&str>,
    user: Option<i64>, acting: Option<i64>,
) -> Result<String, Fallback> {
    let (host, key) = instfs_config(test)?;
    let mut resource = match request {
        InstFsRequest::Thumbnail { .. } => format!("/thumbnails/{instfs_uuid}"),
        InstFsRequest::File { .. } => format!("/files/{instfs_uuid}"),
    };
    if matches!(request, InstFsRequest::File { .. })
        && let Some(dn) = att.display_name.as_deref().or(att.filename.as_deref())
    {
        resource.push('/');
        resource.push_str(&encode_unreserved(dn));
    }
    let iat = if expires_in >= 3600 {
        // Like Ruby's String#hash, use a process-local seed to stagger expiry.
        use std::hash::BuildHasher;
        static SEED: std::sync::OnceLock<std::hash::RandomState> = std::sync::OnceLock::new();
        let window = expires_in / 2;
        let offset = SEED.get_or_init(Default::default).hash_one(&resource) as i64;
        now - (now.wrapping_sub(offset)).rem_euclid(window)
    } else {
        now
    };
    let mut claims = Map::new();
    claims.insert("iat".into(), json!(iat));
    claims.insert("user_id".into(), json!(user.map(|id| id.to_string())));
    claims.insert("resource".into(), json!(resource));
    claims.insert("host".into(), json!(oauth_host));
    claims.insert("jti".into(), json!(crate::page::uuid_v4()));
    if let Some(url) = fallback_url {
        claims.insert("fallback_url".into(), json!(url));
    }
    if let Some(acting) = acting {
        claims.insert("acting_as_user_id".into(), json!(acting.to_string()));
    }
    claims.insert("exp".into(), json!(iat + expires_in));
    let token = sign_hs512(&Value::Object(claims), &key);
    let prefix = match request {
        InstFsRequest::File { download: true } => "download=1&".into(),
        InstFsRequest::Thumbnail {
            geometry: Some(size),
        } => format!("geometry={}&", cgi_escape(size)),
        _ => String::new(),
    };
    let host = if host.is_empty() { origin } else { &host };
    Ok(format!("{host}{resource}?{prefix}token={token}"))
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
    let config = crate::dynamic_settings::find(None).tree("private");
    let mut host = u.host.to_owned();
    if config
        .get_failsafe(
            Some(pool),
            call.ctx.app.test_mode,
            "attachment_specific_file_domain",
        )
        .await
        .as_deref()
        == Some("true")
    {
        let separator = config
            .get_failsafe(
                Some(pool),
                call.ctx.app.test_mode,
                "attachment_specific_file_domain_separator",
            )
            .await
            .unwrap_or_else(|| ".".into());
        let shard = canvas_db::default_shard_id(pool).await?;
        host = format!("a{shard}-{}{separator}{host}", u.att.id);
    }
    let now = call.ctx.clock.now().timestamp();
    let scheme = call.origin.split("://").next().unwrap_or("http");
    let mut fallback_url = u
        .fallback
        .clone()
        .unwrap_or_else(|| format!("{}{}", call.origin, u.fullpath));
    let has_query = fallback_url
        .split_once('?')
        .is_some_and(|(_, q)| !q.is_empty());
    fallback_url.push_str(if has_query { "&" } else { "?" });
    fallback_url.push_str(&format!("fallback_ts={now}"));

    let mut claims = Map::new();
    if let Some(login) = &call.ctx.login {
        if let Source::Token(access) = &login.source {
            let base = crate::session_sync::global_base(pool).await?;
            claims.insert(
                "developer_key_id".into(),
                json!((base + access.developer_key_id).to_string()),
            );
        }
        let base = crate::session_sync::global_base(pool).await?;
        claims.insert("user_id".into(), json!((base + login.user.id).to_string()));
        if let Some(real) = &login.real
            && real.user.id != login.user.id
        {
            claims.insert(
                "real_user_id".into(),
                json!((base + real.user.id).to_string()),
            );
        }
    }
    claims.insert("attachment_id".into(), json!(u.att.id.to_string()));
    claims.insert("permission".into(), json!(u.permission));
    claims.insert(
        "root_account_id".into(),
        json!(call.ctx.domain_root_account.id.to_string()),
    );
    claims.insert("oauth_host".into(), json!(request_host(call)));
    claims.insert("return_url".into(), json!(u.return_url));
    claims.insert("fallback_url".into(), json!(fallback_url));
    if safe_files_jti(call).await? {
        let jti = crate::page::uuid_v4();
        if !call.ctx.app.test_mode
            && let Ok(mut cache) = crate::routes::auth::redis_client::RedisClient::connect(false)
        {
            let _ = cache.setex(&format!("sf_verifier:{jti}"), 300, "true");
        }
        claims.insert("jti".into(), json!(jti));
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
    opts.push(if u.download {
        ("download_frd", "1".into())
    } else {
        ("inline", "1".into())
    });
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
            format!(
                "/{kind}/{id}/files/{}/{}",
                u.att.id,
                escape_path(&format!("{folder}/{display}"))
            )
        }
        None => format!("/files/{}/download", u.att.id),
    };
    opts.sort_by(|a, b| a.0.cmp(b.0));
    let query: Vec<String> = opts
        .iter()
        .map(|(k, v)| format!("{k}={}", cgi_escape(v)))
        .collect();
    Ok(format!("{scheme}://{host}{path}?{}", query.join("&")))
}

/// `Attachment#folder_path`: `folder.full_name`, else root folder name for the context.
async fn attachment_folder_path(
    pool: &canvas_db::PgPool,
    att: &AttachmentRow,
) -> Result<String, Fallback> {
    if let Some(f) = att.folder_id
        && let Some(name) = fdb::folder_by_id(pool, f).await?.and_then(|f| f.full_name)
    {
        return Ok(name);
    }
    Ok(match att.context_type.as_deref() {
        Some(ct @ ("Course" | "Group" | "User" | "Account")) => {
            fdb::root_folder_name(ct).to_string()
        }
        _ => String::new(),
    })
}

/// `matches_full_display_path?(path) || matches_full_path?(path)`.
pub(super) async fn matches_path(
    pool: &canvas_db::PgPool,
    att: &AttachmentRow,
    path: &str,
) -> Result<bool, Fallback> {
    let folder = attachment_folder_path(pool, att).await?;
    let same = |p: String| {
        let un = unescape(&p);
        p == path
            || un.as_deref() == Some(path)
            || p.eq_ignore_ascii_case(path)
            || un.is_some_and(|u| u.eq_ignore_ascii_case(path))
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
    let Some(target) = canvas_flags::Target::load(
        &env,
        canvas_db::feature_flags::ContextRef::Account(site_admin),
    )
    .await
    .map_err(crate::api::raised::db_err)?
    else {
        return Ok(false);
    };
    env.feature_enabled(&target, "safe_files_jti")
        .await
        .map_err(crate::api::raised::db_err)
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
    format!(
        "{signing}.{}",
        URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes())
    )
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
        assert_eq!(
            escape_path("course files/my file+(1).txt"),
            "course%20files/my%20file%2B(1).txt"
        );
        assert_eq!(
            escape_path("course files/test my file? hai!&.png"),
            "course%20files/test%20my%20file%3F%20hai!%26.png"
        );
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

/// A quiz service token may grant access outside the original course only
/// after InstFS confirms the signed resource's tenant link.
pub(super) async fn linked_resource(call: &Call, id: i64) -> Result<bool, Fallback> {
    let (Some(raw), Some(uuid)) = (call.params.get("access_token"), call.params.get("instfs_id")) else {
        return Ok(false);
    };
    if !call.ctx.login.as_ref().is_some_and(|l| matches!(l.source, Source::InstAccess)) {
        return Ok(false);
    }
    let now = call.ctx.clock.now().timestamp();
    let crate::inst_access::ParseOutcome::Valid(token) = crate::inst_access::parse(&call.ctx.app, raw, now).await else {
        return Ok(false);
    };
    let (Some(resource), Some(tenant)) = (token.file_resource, token.tenant_auth) else { return Ok(false) };
    let path = resource.split('?').next().unwrap_or_default().trim_start_matches('/');
    let path = path.strip_prefix("api/v1/").unwrap_or(path);
    let parts = path.split('/').collect::<Vec<_>>();
    let file = match &parts[..] {
        ["files", file] | ["files", file, "download" | "preview"]
        | ["courses" | "groups" | "users" | "accounts", _, "files", file]
        | ["courses" | "groups" | "users" | "accounts", _, "files", file, "download" | "preview"] => *file,
        _ => return Ok(false),
    };
    if file != id.to_string() || uuid.is_empty() || !uuid.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        || !canvas_db::submissions_rows::plugin_setting_enabled(call.ctx.app.db.default_pool(), "inst_fs").await?
    {
        return Ok(false);
    }
    let test = call.ctx.app.test_mode;
    let (host, key) = instfs_config(test)?;
    if host.is_empty() || key.is_empty() { return Ok(false); }
    let path = format!("/files/{uuid}/metadata");
    let bearer = sign_hs512(&json!({"iat":now, "resource":path, "tenant_auth":tenant, "exp":now+300}), &key);
    let response = crate::canvas_http::get_with_bearer(&format!("{host}{path}?"), &bearer, test).await;
    Ok(response.is_ok_and(|r| r.status == 200 && serde_json::from_slice::<Value>(&r.body)
        .is_ok_and(|v| v.as_object().is_some_and(|obj| !obj.is_empty()))))
}
