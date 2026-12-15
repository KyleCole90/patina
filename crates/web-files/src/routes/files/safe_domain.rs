//! HostUrl, AccessVerifier and InstFS signed file URLs.

pub use canvas_web_core::routes::files::safe_domain::*;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use canvas_db::files_store::AttachmentRow;
use hmac::Mac;
use serde_json::{Value, json};

use crate::Source;
use crate::api::{Call, Fallback};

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
