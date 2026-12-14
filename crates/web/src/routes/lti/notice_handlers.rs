//! `Lti::IMS::NoticeHandlersController` (LTI Platform Notification
//! Service): `index` lists a tool's handlers, `update` subscribes or
//! unsubscribes one notice type. The context is the tool's own. A
//! subscription that would send a notice (hello world), or whose URL needs
//! `matches_tool_domain?`'s looser matching, falls back before any write.

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::{lti_ags as rows, lti_rows as db};
use serde_json::{Map, Value, json};

use super::advantage::{self, AuthedKey, all_of, render_error};
use super::ags_line_items::cache_headers;
use super::crypto::hmac_sha1_hex;
use canvas_core::id::IDS_PER_SHARD;
use super::ims_services::{ServiceCall, serve_lti_service};
use crate::AppState;
use crate::api::{Fallback, Param};

const PNS: &str = "https://purl.imsglobal.org/spec/lti/scope/noticehandlers";
const HELLO_WORLD: &str = "LtiHelloWorldNotice";
const ALL: [&str; 4] = [HELLO_WORLD, "LtiAssetProcessorSubmissionNotice", "LtiContextCopyNotice", "LtiAssetProcessorContributionNotice"];

pub async fn index(State(app): State<AppState>, Path(tool_id): Path<String>, req: Request) -> Response {
    cache_headers(serve_lti_service(app, req, move |call| async move { index_action(&call, &tool_id).await }).await)
}

pub async fn update(State(app): State<AppState>, Path(tool_id): Path<String>, req: Request) -> Response {
    cache_headers(serve_lti_service(app, req, move |call| async move { update_action(&call, &tool_id).await }).await)
}

/// What the checks found.
struct Checked {
    key: AuthedKey,
    tool: db::ExternalToolRow,
    /// the tool context's `lti_context_id`, if saved
    context_opaque: Option<String>,
    account_id: i64,
    course_id: Option<i64>,
    root_account_id: i64,
}

/// `LtiServices`' token checks, then `verify_active_in_account`,
/// `verify_context`, `verify_tool` and `validate_tool_id` against
/// `ContextExternalTool.active.find(params[:context_external_tool_id])`.
async fn check(call: &ServiceCall, raw_tool_id: &str) -> Result<Result<Checked, Response>, Fallback> {
    let key = match advantage::authenticate(call, all_of(&[PNS])).await? {
        Ok(k) => k,
        Err(res) => return Ok(Err(res)),
    };
    // a missing tool renders 404, then calls `context` on the rendered string
    let Some(t) = advantage::tool_context(call, raw_tool_id).await? else {
        let _ = call.rendered.set(super::ims_services::Rendered::NotFound);
        return Err(Fallback::raised("NoMethodError", "undefined method 'context' for an instance of String".into()));
    };
    if let Some(res) = advantage::verify_tool_context(call, &key, &t).await? {
        return Ok(Err(res));
    }
    if t.tool.developer_key_id != Some(key.key.id) {
        return Ok(Err(render_error(StatusCode::FORBIDDEN, "forbidden", "permission denied")));
    }
    Ok(Ok(Checked { key, tool: t.tool, context_opaque: t.lti_context_id, account_id: t.account_id, course_id: t.course_id, root_account_id: t.root_account_id }))
}

fn handler_json(notice_type: &str, url: &str, max_batch_size: Option<i32>) -> Value {
    let mut m = Map::new();
    m.insert("notice_type".into(), json!(notice_type));
    m.insert("handler".into(), json!(url));
    if let Some(n) = max_batch_size {
        m.insert("max_batch_size".into(), json!(n));
    }
    Value::Object(m)
}

fn empty_json(notice_type: &str) -> Value {
    json!({ "notice_type": notice_type, "handler": "" })
}

async fn index_action(call: &ServiceCall, raw_tool_id: &str) -> Result<Response, Fallback> {
    let c = match check(call, raw_tool_id).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let found = rows::notice_handlers(&call.pool, c.tool.id).await?;
    let mut list: Vec<Value> = found.iter().map(|(t, u, n)| handler_json(t, u, *n)).collect();
    for t in ALL.iter().filter(|t| !found.iter().any(|(f, _, _)| f == *t)) {
        list.push(empty_json(t));
    }
    // `tool.deployment_id`: `opaque_identifier_for(context)` saves a missing id
    let context_opaque = match c.context_opaque {
        Some(id) => id,
        None => {
            let (kind, id) = match c.course_id {
                Some(id) => ("Course", id),
                None => ("Account", c.account_id),
            };
            let shard = canvas_db::default_shard_id(&call.pool).await?;
            save_opaque_id(&call.pool, call.app.encryption_keys.current(), shard, kind, id, call.clock.now_naive()).await?
        }
    };
    let body = json!({
        "client_id": c.key.dk_global,
        "deployment_id": super::settings::deployment_id(c.tool.id, &context_opaque),
        "notice_handlers": list,
    });
    Ok(call.json(StatusCode::OK, body))
}

/// An http(s) URL's lowercased scheme, host and explicit non-default port
/// (`Addressable::URI#normalized_site`); `None` for anything else.
fn site_parts(url: &str) -> Option<(String, String, Option<u16>)> {
    let (scheme, rest) = url.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if !matches!(scheme.as_str(), "http" | "https") {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.contains('@') || authority.contains('[') {
        return None;
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h, Some(p.parse::<u16>().ok()?)),
        None => (authority, None),
    };
    if host.is_empty() || !host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-') {
        return None;
    }
    let default = if scheme == "http" { 80 } else { 443 };
    Some((scheme, host.to_ascii_lowercase(), port.filter(|p| *p != default)))
}

fn site(url: &str) -> Option<String> {
    site_parts(url).map(|(s, h, p)| match p {
        Some(p) => format!("{s}://{h}:{p}"),
        None => format!("{s}://{h}"),
    })
}

async fn update_action(call: &ServiceCall, raw_tool_id: &str) -> Result<Response, Fallback> {
    let c = match check(call, raw_tool_id).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    // `params.require(:notice_type)`: `blank?`, but `false` passes
    let notice_type = match call.params.value("notice_type") {
        None => None,
        Some(p) if p.blank() => None,
        Some(Param::Str(s)) => Some(s.clone()),
        // any other value is not in `NoticeTypes::ALL`
        Some(_) => Some(String::new()),
    };
    let Some(notice_type) = notice_type else {
        return Ok(call.json(
            StatusCode::BAD_REQUEST,
            json!({ "errors": [{ "message": "notice_type is missing" }] }),
        ));
    };
    // `handler_url.present?`; the `url` column casts `true` to "t"
    let handler = match call.params.value("handler") {
        None | Some(Param::Null | Param::Bool(false)) => None,
        Some(Param::Str(s)) => Some(s.clone()),
        Some(Param::Bool(true)) => Some("t".to_string()),
        Some(p) if p.blank() => None,
        Some(p) => Some(p.ruby_to_s()),
    };
    let bad_request = |m: &str| render_error(StatusCode::BAD_REQUEST, "bad_request", m);
    let Some(handler) = handler else {
        return Ok(bad_request("handler must be a valid URL or an empty string"));
    };
    if handler.trim().is_empty() && !handler.is_empty() {
        return Ok(bad_request("handler must be a valid URL or an empty string"));
    }
    if !ALL.contains(&notice_type.as_str()) {
        return Ok(bad_request(&format!("Validation failed: Notice type unknown, must be one of [{}]", ALL.join(", "))));
    }
    let now = call.now_naive();
    if handler.is_empty() {
        rows::delete_notice_handlers(&call.pool, c.tool.id, &notice_type, now).await?;
        return Ok(call.json(StatusCode::OK, empty_json(&notice_type)));
    }
    // write-safety-reset: the delete branch above returns
    if notice_type == HELLO_WORLD {
        notice_signing(&call.pool, call.app.test_mode).await?;
    }
    let mut errs: Vec<&'static str> = Vec::new();
    let max_batch_size = match call.params.value("max_batch_size") {
        None | Some(Param::Null) => None,
        Some(Param::Str(s)) if s.trim().is_empty() => None,
        Some(Param::Str(s) | Param::Num(s)) => {
            let t = s.trim();
            if let Ok(n) = t.parse::<i128>() {
                if n < 10 {
                    errs.push("Max batch size must be greater than or equal to 10");
                    None
                } else {
                    Some(n)
                }
            } else if t.parse::<f64>().is_ok_and(|f| f.is_finite()) {
                errs.push("Max batch size must be an integer");
                None
            } else {
                errs.push("Max batch size is not a number");
                None
            }
        }
        Some(_) => {
            errs.push("Max batch size is not a number");
            None
        }
    };
    // `validate_tool_url`: the tool's domain or a redirect URI's site
    match site(&handler) {
        None => {
            errs.push("Url is not a valid URL");
        }
        Some(handler_site) => {
            let host = site_parts(&handler).map(|(_, h, _)| h);
            let matches_host = |target: &str| {
                let t = target.to_ascii_lowercase();
                host.as_deref().is_some_and(|h| h == t || h.ends_with(&format!(".{t}")))
            };
            let domain_ok = c.tool.domain.as_deref().is_some_and(matches_host)
                || c.tool
                    .url
                    .as_deref()
                    .and_then(site_parts)
                    .is_some_and(|(_, h, _)| matches_host(&h));
            let redirect_ok = c.key.key.redirect_uris.iter().any(|r| *r == handler || site(r).as_deref() == Some(handler_site.as_str()));
            if !domain_ok && !redirect_ok {
                errs.push("Url should match tool's domain or redirect uri");
            }
        }
    }
    if !errs.is_empty() {
        return Ok(bad_request(&format!("Validation failed: {}", errs.join(", "))));
    }
    rows::delete_notice_handlers(&call.pool, c.tool.id, &notice_type, now).await?;
    // The old handler has already been deleted when the INSERT casts its integer.
    let max_batch_size = max_batch_size.map(crate::api::raised::int4).transpose().map_err(Fallback::after_write)?;
    rows::insert_notice_handler(&call.pool, c.tool.id, c.account_id, c.root_account_id, &notice_type, &handler, max_batch_size, now).await.map_err(Fallback::after_write)?;
    // `send_notices` with the hello world builder
    if notice_type == HELLO_WORLD {
        return Err(unsigned_notice_after_write());
    }
    Ok(call.json(StatusCode::OK, handler_json(&notice_type, &handler, max_batch_size)))
}

/// `NoticeBuilder#build` signs each notice with `Lti::KeyStorage.present_key`
/// before `Services::NotificationService.process`. Without a key (the test
/// stack) the signing raises, as [`unsigned_notice`] does. A configured key
/// needs the notice JWT and its SQS delivery, which aren't ported.
pub(super) async fn notice_signing(pool: &canvas_db::PgPool, test_mode: bool) -> Result<(), Fallback> {
    if super::authorize::present_key_raw(pool, test_mode).await.is_some() {
        return Err(Fallback("PNS notice JWT and its delivery"));
    }
    Ok(())
}

const UNSIGNED: &str = "undefined method 'sign' for nil";

/// `private_key.sign` on the nil present key.
pub(super) fn unsigned_notice() -> Fallback {
    Fallback::raised("NoMethodError", UNSIGNED.into())
}

/// [`unsigned_notice`] once the notice's records are saved.
pub(super) fn unsigned_notice_after_write() -> Fallback {
    Fallback::after_write(crate::after_write::RubyError { class: "NoMethodError", message: UNSIGNED.into() })
}

/// `Lti::V1p1::Asset.opaque_identifier_for(context)` for a course or an
/// account: its `lti_context_id`, saved when missing.
pub(super) async fn save_opaque_id(
    pool: &canvas_db::PgPool, key: &str, shard: i64, kind: &str, id: i64, now: chrono::NaiveDateTime,
) -> Result<String, canvas_db::Error> {
    let opaque = hmac_sha1_hex(&format!("{}_{}", kind.to_ascii_lowercase(), shard * IDS_PER_SHARD + id), key);
    match kind {
        "Course" => db::set_course_lti_context_id(pool, id, &opaque, now).await?,
        "Account" => db::set_account_lti_context_id(pool, id, &opaque, now).await?,
        _ => {}
    }
    Ok(opaque)
}
