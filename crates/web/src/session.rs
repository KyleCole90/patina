//! The `_normandy_session` cookie, read the way `EncryptedCookieStore` reads
//! it, then narrowed to the keys authentication uses.

use canvas_core::cookie::{CookieKey, rack_unescape};
use canvas_core::id::GlobalId;
use canvas_core::marshal::{self, Value};

pub const COOKIE: &str = "_normandy_session";
/// `config[:expire_after] ||= 1.day` (`config/initializers/session_store.rb`).
pub const EXPIRE_AFTER_SECS: i64 = 86_400;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    /// When the store last wrote the cookie (`session_refreshed_at`).
    pub refreshed_at: i64,
    pub session_id: Option<String>,
    /// `pseudonym_credentials_id` and `pseudonym_credentials` (the persistence token).
    pub credentials: Option<(GlobalId, String)>,
    /// `pseudonym_credentials` when `pseudonym_credentials_id` is nil (newly created pseudonym).
    pub persistence_token: Option<String>,
    /// `become_user_id`, an Integer or a String id in Rails.
    pub become_user_id: Option<String>,
    /// CAS or OIDC logins, whose expiry checks are not ported.
    pub external_login: bool,
    /// `pending_otp`: mid multi-factor login (`check_pending_otp`).
    pub pending_otp: bool,
    /// Keys a page can't be rendered without: `brand_config` (theme editor
    /// preview), `flash`, `require_terms`, `used_remember_me_token`.
    pub unported_page_state: bool,
}

/// `None` wherever Rails would see no session: bad crypto, no timestamp,
/// expired, or a payload that isn't a hash of supported values.
pub fn read(key: &CookieKey, raw_cookie: &str, now: i64) -> Option<Session> {
    let opened = key.open(&rack_unescape(raw_cookie)?).ok()?;
    let ts = i64::from(opened.timestamp?);
    if now > ts + EXPIRE_AFTER_SECS {
        return None;
    }
    let Value::Hash(hash) = marshal::decode(&opened.plain).ok()? else {
        return None;
    };
    let get = |name: &str| {
        hash.entries.iter().find_map(|(k, v)| match k {
            Value::Str(s) if s.bytes == name.as_bytes() => Some(v),
            _ => None,
        })
    };
    let text = |v: &Value| match v {
        Value::Str(s) => String::from_utf8(s.bytes.clone()).ok(),
        _ => None,
    };
    let id_text = |v: &Value| v.as_i64().map(|n| n.to_string()).or_else(|| text(v));
    let raw_token = get("pseudonym_credentials").and_then(text);
    let credentials = match (get("pseudonym_credentials_id"), &raw_token) {
        (Some(id), Some(token)) => id.as_i64().map(GlobalId).map(|g| (g, token.clone())),
        _ => None,
    };
    let persistence_token = if credentials.is_none() {
        raw_token.filter(|t| !t.is_empty())
    } else {
        None
    };
    Some(Session {
        refreshed_at: ts,
        session_id: get("session_id").and_then(text),
        credentials,
        persistence_token,
        become_user_id: get("become_user_id").and_then(id_text),
        external_login: get("cas_session").is_some_and(|v| *v != Value::Nil)
            || get("oidc_id_token_iss").is_some_and(|v| *v != Value::Nil),
        pending_otp: get("pending_otp").is_some_and(|v| !matches!(v, Value::Nil | Value::Bool(false))),
        unported_page_state: ["brand_config", "flash", "require_terms", "used_remember_me_token"]
            .iter()
            .any(|k| get(k).is_some_and(|v| *v != Value::Nil)),
    })
}
