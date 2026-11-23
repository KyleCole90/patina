//! Shared helpers for the `audit` route group: UTC/English guard, `api_find`
//! ID parsing, `pseudonym_json`, `page_view_json`, and `LoggingFilter.filter_uri`.

use canvas_core::id::GlobalId;
use canvas_db::audit_rows::{self, AuditPageView, AuditPseudonym};
use canvas_serializers::{Rows, time};
use serde_json::{Map, Value, json};

use crate::api::{Call, Fallback};
use crate::routes::courses;

/// Checks `set_locale` (English only) and `set_time_zone` (UTC only), plus
/// single-shard guard when `require_single_shard` is true.
pub async fn check_request_env(
    call: &Call,
    accept_language: Option<&str>,
    require_single_shard: bool,
) -> Result<(), Fallback> {
    courses::english(call, accept_language).await?;
    let pool = call.ctx.app.db.default_pool();
    if require_single_shard && audit_rows::has_shards(pool).await? {
        return Err(Fallback("multi-shard audit query"));
    }
    if let Some(login) = &call.ctx.login {
        if let Some(user) = canvas_db::users::profile(pool, login.user.id).await? {
            if user
                .time_zone
                .as_deref()
                .is_some_and(|z| z != "UTC" && z != "Etc/UTC")
            {
                return Err(Fallback("non-UTC user time_zone"));
            }
        }
    }
    if let Some(root) = canvas_db::accounts::layout(pool, call.ctx.domain_root_account.id).await? {
        match root.default_time_zone.as_deref() {
            Some("UTC") | Some("Etc/UTC") => {}
            Some(_) => return Err(Fallback("non-UTC account time_zone")),
            None if !call.ctx.app.test_mode => return Err(Fallback("non-UTC default time_zone")),
            None => {}
        }
    }
    Ok(())
}

/// In test mode (`rails_test_mode.rb:165`), `Account.time_zone_attribute_defaults[:default_time_zone] = "UTC"`.
/// Adjusts loaded root accounts with `NULL` `default_time_zone` so `account_json`
/// and `course_json` emit `"Etc/UTC"` instead of `"America/Denver"`.
pub fn apply_test_mode_utc_default(rows: &mut Rows, test_mode: bool) {
    if !test_mode {
        return;
    }
    for a in rows.account_details.values_mut() {
        if a.root_account_id == 0 && a.default_time_zone.is_none() {
            a.default_time_zone = Some("UTC".to_string());
        }
    }
}

/// Parsed form of an `api_find` ID (`lib/api.rb` `sis_parse_id`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApiId {
    Numeric(i64),
    Sis { kind: String, value: String },
    Uuid(String),
    Invalid,
}

/// Parses an API ID (`id`, `sis_*`, `lti_*`, `hex:sis_*`, `uuid:*`).
/// Cross-shard numeric IDs return `Err(Fallback)`.
pub fn parse_api_id(raw: &str) -> Result<ApiId, Fallback> {
    let s = raw.trim();
    if let Some(rest) = s.strip_prefix("hex:") {
        if let Some((kind, hex_val)) = rest.split_once(':') {
            if (kind.starts_with("sis_") || kind.starts_with("lti_"))
                && !hex_val.is_empty()
                && hex_val.len() % 2 == 0
                && hex_val.bytes().all(|b| b.is_ascii_hexdigit())
            {
                let mut bytes = Vec::with_capacity(hex_val.len() / 2);
                for pair in hex_val.as_bytes().chunks_exact(2) {
                    let hex_str = std::str::from_utf8(pair).unwrap();
                    let b = u8::from_str_radix(hex_str, 16).unwrap();
                    bytes.push(b);
                }
                let val = String::from_utf8(bytes).map_err(|_| Fallback("non-utf8 hex sis id"))?;
                return Ok(ApiId::Sis { kind: kind.to_string(), value: val });
            }
        }
        return Ok(ApiId::Invalid);
    }
    if let Some((kind, val)) = s.split_once(':') {
        if kind == "uuid" {
            if val.len() >= 36
                && val
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'|')
            {
                return Ok(ApiId::Uuid(val.to_string()));
            }
            return Ok(ApiId::Invalid);
        }
        if (kind.starts_with("sis_") || kind.starts_with("lti_"))
            && kind
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
            && !val.is_empty()
        {
            return Ok(ApiId::Sis { kind: kind.to_string(), value: val.to_string() });
        }
        return Ok(ApiId::Invalid);
    }
    if !s.is_empty() && s.len() <= 19 && s.bytes().all(|b| b.is_ascii_digit()) {
        if let Some(gid) = GlobalId::parse(s) {
            if gid.shard() != 0 {
                return Err(Fallback("cross-shard id"));
            }
            return Ok(ApiId::Numeric(gid.local()));
        }
    }
    Ok(ApiId::Invalid)
}

/// Parses a plain ActiveRecord `.find(param)` numeric ID (e.g. `Pseudonym.active.find`).
/// Matches Ruby's `param.to_i` behavior for non-cross-shard IDs: negative or non-numeric -> `None` (404).
pub fn parse_ar_find_id(raw: &str) -> Result<Option<i64>, Fallback> {
    if let Some(gid) = GlobalId::parse(raw.trim()) {
        if gid.shard() != 0 {
            return Err(Fallback("cross-shard id"));
        }
        return Ok(Some(gid.local()));
    }
    // `String#to_i`: negative or non-numeric never matches a positive bigint PK.
    let n = crate::api::paginate::ruby_to_i(raw);
    if n > 0 {
        // e.g. "123abc" -> Rails casts to 123; hand off to Rails to be safe
        return Err(Fallback("non-numeric AR find id with leading digits"));
    }
    Ok(None)
}

/// `Api::V1::Pseudonym#pseudonym_json`.
pub fn pseudonym_json(p: &AuditPseudonym, can_read_sis: bool) -> Value {
    let mut m = Map::new();
    m.insert("id".into(), p.id.into());
    m.insert("user_id".into(), p.user_id.into());
    m.insert("account_id".into(), p.account_id.into());
    m.insert("unique_id".into(), p.unique_id.clone().into());
    if can_read_sis {
        m.insert("sis_user_id".into(), opt_str(p.sis_user_id.as_deref()));
        m.insert("integration_id".into(), opt_str(p.integration_id.as_deref()));
    }
    m.insert("authentication_provider_id".into(), opt_i64(p.authentication_provider_id));
    m.insert("created_at".into(), time(Some(p.created_at)));
    m.insert("workflow_state".into(), p.workflow_state.clone().into());
    m.insert("declared_user_type".into(), opt_str(p.declared_user_type.as_deref()));
    if p.authentication_provider_id.is_some() {
        if let Some(auth_type) = &p.authentication_provider_type {
            m.insert("authentication_provider_type".into(), auth_type.clone().into());
        }
    }
    Value::Object(m)
}

/// `Api::V1::PageView#page_view_json`.
pub fn page_view_json(pv: &AuditPageView) -> Value {
    let mut m = Map::new();
    // Exact key order of `PageView#as_json(include_root: false, methods: EXPORTED_COLUMNS)`
    // after deleting `request_id`, `user_id`, `context_id`, `asset_id`, `real_user_id`, `account_id`:
    m.insert("session_id".into(), opt_str(pv.session_id.as_deref()));
    m.insert("url".into(), opt_str(pv.url.as_deref().map(filter_uri).as_deref()));
    m.insert("context_type".into(), opt_str(pv.context_type.as_deref()));
    m.insert("asset_type".into(), opt_str(pv.asset_type.as_deref()));
    m.insert("controller".into(), opt_str(pv.controller.as_deref()));
    m.insert("action".into(), opt_str(pv.action.as_deref()));
    m.insert("interaction_seconds".into(), opt_f64(pv.interaction_seconds));
    m.insert("created_at".into(), time(Some(pv.created_at)));
    m.insert("updated_at".into(), time(Some(pv.updated_at)));
    m.insert("developer_key_id".into(), opt_i64(pv.developer_key_id));
    m.insert("user_request".into(), opt_bool(pv.user_request));
    m.insert("render_time".into(), opt_f64(pv.render_time));
    m.insert("user_agent".into(), opt_str(pv.user_agent.as_deref()));
    m.insert("asset_user_access_id".into(), opt_i64(pv.asset_user_access_id));
    m.insert("participated".into(), opt_bool(pv.participated));
    m.insert("summarized".into(), opt_bool(pv.summarized));
    m.insert("http_method".into(), opt_str(pv.http_method.as_deref()));
    m.insert("remote_ip".into(), opt_str(pv.remote_ip.as_deref()));
    m.insert("id".into(), pv.request_id.clone().into());
    m.insert("contributed".into(), false.into());
    m.insert(
        "links".into(),
        json!({
            "user": pv.user_id,
            "context": pv.context_id,
            "asset": pv.asset_id,
            "real_user": pv.real_user_id,
            "account": pv.account_id,
        }),
    );
    let app_name = match pv.developer_key_id {
        None => Value::Null,
        Some(dk_id) => match &pv.developer_key_name {
            Some(name) => Value::String(name.clone()),
            None => Value::String(dk_id.to_string()),
        },
    };
    m.insert("app_name".into(), app_name);
    Value::Object(m)
}

/// `LoggingFilter.filter_uri`: replaces values of filtered query params with `[FILTERED]`.
fn filter_uri(uri: &str) -> String {
    const FILTERED: &[&str] = &[
        "password",
        "old_password",
        "password_confirmation",
        "auth_password",
        "access_token",
        "api_key",
        "client_secret",
        "fb_sig_friends",
        "refresh_token",
        "session_token",
        "pseudonym[password]",
        "pseudonym_session[password]",
        "login[password]",
        "login[old_password]",
    ];
    let Some(q_idx) = uri.find('?') else {
        return uri.to_string();
    };
    let mut out = String::with_capacity(uri.len());
    out.push_str(&uri[..=q_idx]);
    let qs = &uri[q_idx + 1..];
    for (i, part) in qs.split('&').enumerate() {
        if i > 0 {
            out.push('&');
        }
        if let Some((k, v)) = part.split_once('=') {
            if !v.is_empty() && FILTERED.contains(&k) {
                out.push_str(k);
                out.push_str("=[FILTERED]");
                continue;
            }
        }
        out.push_str(part);
    }
    out
}

pub fn opt_str(v: Option<&str>) -> Value {
    v.map_or(Value::Null, |s| Value::String(s.to_string()))
}

pub fn opt_i64(v: Option<i64>) -> Value {
    v.map_or(Value::Null, Value::from)
}

pub fn opt_f64(v: Option<f64>) -> Value {
    v.and_then(serde_json::Number::from_f64)
        .map_or(Value::Null, Value::Number)
}

pub fn opt_bool(v: Option<bool>) -> Value {
    v.map_or(Value::Null, Value::from)
}
