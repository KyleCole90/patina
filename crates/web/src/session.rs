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
    /// The `flash` a redirect left (`FlashHash#from_session_value`, discarded
    /// keys dropped) as (key, message) pairs, when every key is one
    /// `flash_notices` renders and every message a String. `None` without
    /// a flash or for one the port can't render.
    pub flash: Option<Vec<(String, String)>>,
    /// [`Session::unported_page_state`] for some key other than a `flash`
    /// that [`Session::flash`] holds.
    pub page_state_besides_flash: bool,
}

/// The `Set-Cookie` value for `raw_cookie`'s session without its `flash`
/// (`FlashHash` sweeping it), sealed the way `SessionHash::to_set_cookie` does.
pub fn without_flash(key: &CookieKey, raw_cookie: &str, now: i64) -> Option<String> {
    let opened = key.open(&rack_unescape(raw_cookie)?).ok()?;
    let Value::Hash(hash) = marshal::decode(&opened.plain).ok()? else {
        return None;
    };
    let mut hash = (*hash).clone();
    let before = hash.entries.len();
    hash.entries.retain(|(k, _)| !matches!(k, Value::Str(s) if s.bytes == b"flash"));
    if hash.entries.len() == before {
        return None;
    }
    let plain = marshal::encode(&Value::Hash(std::rc::Rc::new(hash)));
    let mut iv = [0u8; 16];
    getrandom::fill(&mut iv).ok()?;
    let sealed = key.seal(&plain, iv, u32::try_from(now).ok()?);
    Some(format!("{COOKIE}={}; path=/; HttpOnly; SameSite=Lax", canvas_core::cookie::rack_escape(&sealed)))
}

/// `ApplicationController#flash_notices` keys.
const FLASH_KEYS: &[&str] = &["error", "warning", "info", "notice", "html_notice"];

fn flash_pairs(v: &Value) -> Option<Vec<(String, String)>> {
    let text = |v: &Value| match v {
        Value::Str(s) => String::from_utf8(s.bytes.clone()).ok(),
        Value::Symbol(s) => Some(s.clone()),
        _ => None,
    };
    let Value::Hash(h) = v else { return None };
    let field = |name: &str| {
        h.entries.iter().find_map(|(k, v)| (text(k).as_deref() == Some(name)).then_some(v))
    };
    let discard: Vec<String> = match field("discard") {
        None | Some(Value::Nil) => vec![],
        Some(Value::Array(a)) => a.iter().map(text).collect::<Option<_>>()?,
        Some(_) => return None,
    };
    let Some(Value::Hash(flashes)) = field("flashes") else { return None };
    let mut out = vec![];
    for (k, v) in &flashes.entries {
        let k = text(k)?;
        if discard.contains(&k) {
            continue;
        }
        if !FLASH_KEYS.contains(&k.as_str()) {
            return None;
        }
        let Value::Str(s) = v else { return None };
        out.push((k, String::from_utf8(s.bytes.clone()).ok()?));
    }
    Some(out)
}

/// `SessionsTimeout#get_cookie`: reads `session_timeout` (minutes) from the
/// `sessions` plugin setting when enabled, else falls back to [`EXPIRE_AFTER_SECS`].
pub fn expire_after_from_plugin(row: Option<(Option<String>, Option<bool>)>) -> i64 {
    let Some((Some(raw), disabled)) = row else {
        return EXPIRE_AFTER_SECS;
    };
    if disabled.unwrap_or(false) {
        return EXPIRE_AFTER_SECS;
    }
    let Ok(doc) = canvas_core::yaml::decode(&raw) else {
        return EXPIRE_AFTER_SECS;
    };
    let entries = match &doc {
        canvas_core::yaml::Value::Hash(e)
        | canvas_core::yaml::Value::HashWithIndifferentAccess(e) => e,
        _ => return EXPIRE_AFTER_SECS,
    };
    let val = entries.iter().find_map(|(k, v)| match k {
        canvas_core::yaml::Value::Str(s) | canvas_core::yaml::Value::Symbol(s)
            if s == "session_timeout" =>
        {
            Some(v)
        }
        _ => None,
    });
    match val {
        Some(canvas_core::yaml::Value::Int(n)) => n.saturating_mul(60),
        Some(canvas_core::yaml::Value::Float(f)) if f.is_finite() => (f * 60.0) as i64,
        Some(canvas_core::yaml::Value::Str(s)) if !s.trim().is_empty() => {
            (ruby_to_f(s) * 60.0) as i64
        }
        _ => EXPIRE_AFTER_SECS,
    }
}

/// Ruby `String#to_f`: parses leading optional sign + digits/decimal/exponent, else `0.0`.
fn ruby_to_f(s: &str) -> f64 {
    let t = s.trim_start();
    if let Ok(v) = t.parse::<f64>()
        && v.is_finite()
    {
        return v;
    }
    let bytes = t.as_bytes();
    let mut i = 0;
    if i < bytes.len() && matches!(bytes[i], b'+' | b'-') {
        i += 1;
    }
    let start_digits = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b'.' {
        let dot = i;
        i += 1;
        let frac_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == frac_start {
            i = dot;
        }
    }
    if i == start_digits {
        return 0.0;
    }
    t[..i].parse::<f64>().ok().filter(|v| v.is_finite()).unwrap_or(0.0)
}

/// `None` wherever Rails would see no session: bad crypto, no timestamp,
/// expired, or a payload that isn't a hash of supported values.
pub fn read(key: &CookieKey, raw_cookie: &str, now: i64) -> Option<Session> {
    read_with_expiry(key, raw_cookie, now, EXPIRE_AFTER_SECS)
}

/// Like [`read`], using an explicit `expire_after` window in seconds
/// (`SessionsTimeout` middleware override).
pub fn read_with_expiry(
    key: &CookieKey,
    raw_cookie: &str,
    now: i64,
    expire_after: i64,
) -> Option<Session> {
    let opened = key.open(&rack_unescape(raw_cookie)?).ok()?;
    let ts = i64::from(opened.timestamp?);
    if now > ts.saturating_add(expire_after) {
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
    let flash = get("flash").filter(|v| **v != Value::Nil).and_then(flash_pairs);
    let page_state_besides_flash = ["brand_config", "require_terms", "used_remember_me_token"]
        .iter()
        .any(|k| get(k).is_some_and(|v| *v != Value::Nil))
        || (get("flash").is_some_and(|v| *v != Value::Nil) && flash.is_none());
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
        flash,
        page_state_besides_flash,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expire_after_from_plugin_parses_sessions_timeout() {
        assert_eq!(expire_after_from_plugin(None), EXPIRE_AFTER_SECS);
        assert_eq!(
            expire_after_from_plugin(Some((Some("---\nsession_timeout: '1'\n".into()), Some(false)))),
            60
        );
        assert_eq!(
            expire_after_from_plugin(Some((Some("---\n:session_timeout: 2.5\n".into()), None))),
            150
        );
        assert_eq!(
            expire_after_from_plugin(Some((Some("---\nsession_timeout: '1'\n".into()), Some(true)))),
            EXPIRE_AFTER_SECS
        );
        assert_eq!(
            expire_after_from_plugin(Some((Some("---\nsession_timeout: ''\n".into()), Some(false)))),
            EXPIRE_AFTER_SECS
        );
    }
}
