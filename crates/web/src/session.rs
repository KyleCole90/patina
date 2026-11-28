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
    /// preview), `flash`, `microfrontend_overrides` (the layout's override
    /// indicator), `require_terms`, `used_remember_me_token`.
    pub unported_page_state: bool,
    /// The `flash` a redirect left (`FlashHash#from_session_value`, discarded
    /// keys dropped) as (key, message) pairs, when every key is one
    /// `flash_notices` renders and every message a String. `None` without
    /// a flash or for one the port can't render.
    pub flash: Option<Vec<(String, String)>>,
    /// [`Session::unported_page_state`] for some key other than a `flash`
    /// that [`Session::flash`] holds, or `require_terms`.
    pub page_state_besides_flash: bool,
    /// `require_terms`: every HTML GET renders `shared/terms_required`.
    pub require_terms: bool,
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
    let page_state_besides_flash = ["brand_config", "microfrontend_overrides", "used_remember_me_token"]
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
        unported_page_state: ["brand_config", "flash", "microfrontend_overrides", "require_terms", "used_remember_me_token"]
            .iter()
            .any(|k| get(k).is_some_and(|v| *v != Value::Nil)),
        flash,
        page_state_besides_flash,
        require_terms: get("require_terms").is_some_and(|v| !matches!(v, Value::Nil | Value::Bool(false))),
    })
}

/// `ApplicationController#require_reacceptance_of_terms`: an HTML GET while
/// `session[:require_terms]` is set renders `shared/terms_required` with a 401.
pub(crate) async fn terms_required(mut req: crate::page::Req) -> Result<axum::response::Response, crate::api::Fallback> {
    use crate::api::Fallback;
    use crate::page::{Page, Shell};
    // `verified_file_request?` skips the filter
    if req.params.get("verifier").is_some() {
        return Err(Fallback("require_terms with a file verifier"));
    }
    if req.ctx.login.is_none() {
        return Err(Fallback("require_terms without a login"));
    }
    if let Some(s) = req.ctx.session.as_mut() {
        s.require_terms = false;
    }
    let shell = Shell::load(&req).await?;
    let pool = req.ctx.app.db.default_pool();
    // `terms_required?` creates the account's row when it has none
    if shell.root.id == 0 {
        return Err(Fallback("terms_required on the dummy root account"));
    }
    let setting_required = canvas_db::settings::get(pool, "terms_required").await?.is_none_or(|v| v == "true");
    let account_required = shell.root_settings.get("account_terms_required").is_none()
        || shell.root_settings.truthy("account_terms_required");
    let (terms_type, passive) = canvas_db::auth_rows::ensure_terms_of_service(
        pool,
        shell.root.id,
        !(setting_required && account_required),
        req.ctx.clock.now_naive(),
    )
    .await?;
    let terms_required = !(terms_type == "no_terms" || passive);
    let a = crate::page::assets::get().map_err(Fallback)?;
    let logo = a.url_for("images/login/canvas-logo@2x.png").ok_or(Fallback("asset login logo"))?;
    // `form_tag` emits a token only while forgery protection is on
    let csrf_input = if req.ctx.csrf.protect {
        let mut pad = [0u8; canvas_core::csrf::TOKEN_LEN];
        getrandom::fill(&mut pad).map_err(|_| Fallback("csrf pad"))?;
        let token = canvas_core::csrf::mask(&req.ctx.csrf.token, pad);
        format!(r#"<input type="hidden" name="authenticity_token" value="{}" autocomplete="off" />"#, crate::page::nav::esc(&token))
    } else {
        String::new()
    };
    let content = format!(
        r#"<form class="reaccept_terms ic-Login-confirmation" id="modal-box" action="/api/v1/users/self" accept-charset="UTF-8" method="post"><input name="utf8" type="hidden" value="&#x2713;" autocomplete="off" /><input type="hidden" name="_method" value="put" autocomplete="off" />{csrf_input}
  <header class="ic-Login-confirmation__header">
    <img class="ic-Login-confirmation__logo" alt="Canvas by Instructure" src="{logo}" />
  </header>
  <div class="ic-Login-confirmation__content">
    <h2 class="ic-Login-confirmation__headline">Acceptable Use Policy</h2>
    <p>
      <p>
        Either you&#39;re a new user or the <span class="terms_of_service_link">Acceptable Use Policy</span> has changed since you last agreed to it. Please agree to the <span class="terms_of_service_link">Acceptable Use Policy</span> before you continue.
      </p>
      <label class="checkbox">
        <input type="checkbox" name="user[terms_of_use]" value="1">
        I agree to the <span class="terms_of_service_link">Acceptable Use Policy</span>.
      </label>
      <input type="hidden" name="redirect_to_previous" value="true" />
    </p>
    <div class="button_box ic-Login-confirmation__actions">
      <a class="btn logout" rel="nofollow" data-method="delete" href="/logout">Cancel</a>
      <button type="submit" class="Button Button--primary">Submit</button>
    </div>
  </div>
</form>"#,
    );
    let mut js_bundles = vec!["terms_of_use"];
    if terms_required {
        js_bundles.push("terms_of_service_modal");
    }
    let page = Page {
        title: Some("Updated Acceptable Use Policy".into()),
        js_bundles,
        css_bundles: vec!["login_confirm"],
        no_headers: true,
        body_classes: vec!["modal", "body--login-confirmation"],
        content,
        js_env_from_view: true,
        ..Default::default()
    };
    let mut res = crate::page::render(&req, &shell, page).await?;
    *res.status_mut() = axum::http::StatusCode::UNAUTHORIZED;
    Ok(res)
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
