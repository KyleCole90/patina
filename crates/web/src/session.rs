//! The `_normandy_session` cookie, read the way `EncryptedCookieStore` reads
//! it, then narrowed to the keys authentication uses.

use canvas_core::cookie::{CookieKey, rack_unescape};
use canvas_core::id::GlobalId;
use canvas_core::marshal::{self, Value};

pub const COOKIE: &str = "_normandy_session";

/// The cookie store's options, built at boot the way
/// `config/initializers/session_store.rb` builds them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoreOptions {
    pub domain: Option<String>,
    pub secure: bool,
    /// Rack's `samesite=` value; none without one (Canvas leaves
    /// `cookies_same_site_protection` unset).
    pub same_site: Option<&'static str>,
    /// `config[:expire_after] ||= 1.day`, in seconds.
    pub expire_after: i64,
}

impl StoreOptions {
    /// Test mode: no `force_ssl`, no Consul, no `config/session_store.yml`.
    pub const TEST: StoreOptions = StoreOptions { domain: None, secure: false, same_site: None, expire_after: 86_400 };

    /// `base_config` (secure with `same_site: :none` under `force_ssl`)
    /// merged with the `session_store` config (`Canvas.load_config_from_consul`).
    /// Keys the port doesn't model are an error, so the cookie is never
    /// written with attributes Rails wouldn't give it.
    pub fn build(force_ssl: bool, config: Option<&canvas_core::yaml::Value>) -> Result<StoreOptions, String> {
        use canvas_core::yaml::Value;
        let mut o = StoreOptions { secure: force_ssl, same_site: force_ssl.then_some("none"), ..Self::TEST };
        let entries = match config {
            None | Some(Value::Nil) => &[][..],
            Some(c) => c.as_hash().ok_or("session_store config is not a Hash")?,
        };
        for (k, v) in entries {
            let (Value::Str(k) | Value::Symbol(k)) = k else { return Err(format!("session_store key {k:?}")) };
            let truthy = !matches!(v, Value::Nil | Value::Bool(false));
            match (k.as_str(), v) {
                // read elsewhere, or by the store's choice Canvas fixes
                ("session_store" | "expire_remember_me_after", _) => {}
                ("key", Value::Str(s)) if s == COOKIE => {}
                ("secure", _) => o.secure = truthy,
                ("domain", Value::Nil) => o.domain = None,
                ("domain", Value::Str(s)) if s != "all" => o.domain = Some(s.clone()),
                ("expire_after", Value::Int(n)) => o.expire_after = *n,
                ("expire_after", Value::Nil) => {}
                ("same_site", Value::Nil | Value::Bool(false)) => o.same_site = None,
                ("same_site", Value::Bool(true)) => o.same_site = Some("strict"),
                ("same_site", Value::Str(s) | Value::Symbol(s)) => {
                    o.same_site = Some(match s.to_ascii_lowercase().as_str() {
                        "lax" => "lax",
                        "strict" => "strict",
                        "none" => "none",
                        other => return Err(format!("session_store same_site {other:?}")),
                    })
                }
                _ => return Err(format!("session_store option {k} = {v:?} is not ported")),
            }
        }
        Ok(o)
    }

    /// The `Set-Cookie` attributes after the value, as Rack writes them.
    fn attrs(&self) -> String {
        let domain = self.domain.as_deref().map(|d| format!("; domain={d}")).unwrap_or_default();
        let secure = if self.secure { "; secure" } else { "" };
        let same_site = self.same_site.map(|s| format!("; samesite={s}")).unwrap_or_default();
        format!("{domain}; path=/{secure}; httponly{same_site}")
    }
}

/// The store's options for this process: `force_ssl` is on in production
/// (`config/environments/production.rb`), and the `session_store` config
/// comes from Consul's private tree, else `config/session_store.yml`
/// (`Canvas.load_config_from_consul`). Test mode reads neither, as the
/// test environment has neither.
pub async fn load_store_options(pool: &canvas_db::PgPool, test_mode: bool) -> Result<StoreOptions, String> {
    if test_mode {
        return Ok(StoreOptions::TEST);
    }
    let env = crate::dynamic_settings::rails_env(false);
    let decode = |text: &str| canvas_core::yaml::decode(text).map_err(|e| format!("session_store config: {e}"));
    let consul = crate::dynamic_settings::find(None)
        .tree("private")
        .get_failsafe(Some(pool), false, "session_store.yml")
        .await;
    let blank = |v: &canvas_core::yaml::Value| v.as_hash().is_none_or(<[_]>::is_empty);
    let mut config = match consul.as_deref() {
        Some(text) => decode(text)?,
        None => canvas_core::yaml::Value::Nil,
    };
    if blank(&config) {
        let root = std::path::PathBuf::from(std::env::var("CANVAS_ROOT").unwrap_or_else(|_| ".".into()));
        config = match std::fs::read_to_string(root.join("config/session_store.yml")) {
            Ok(text) if text.contains("<%") => return Err("config/session_store.yml uses ERB".into()),
            Ok(text) => decode(&text)?.get(&env).cloned().unwrap_or(canvas_core::yaml::Value::Nil),
            Err(_) => canvas_core::yaml::Value::Nil,
        };
    }
    StoreOptions::build(env == "production", Some(&config))
}

static OPTIONS: std::sync::OnceLock<StoreOptions> = std::sync::OnceLock::new();

/// Fixes the store's options for the process; the first call wins.
pub fn configure(o: StoreOptions) {
    let _ = OPTIONS.set(o);
}

pub fn options() -> &'static StoreOptions {
    OPTIONS.get().unwrap_or(&StoreOptions::TEST)
}

/// `options[:expire_after]`.
pub fn expire_after() -> i64 {
    options().expire_after
}

/// `_normandy_session=<sealed>` with the store's attributes.
pub fn set_cookie(sealed: &str) -> String {
    format!("{COOKIE}={}{}", canvas_core::cookie::rack_escape(sealed), options().attrs())
}

/// `MaskingSecrets.masked_token`: `token` under a fresh one-time pad.
pub fn masked_csrf_token(token: &canvas_core::csrf::Raw) -> String {
    let mut pad = [0u8; canvas_core::csrf::TOKEN_LEN];
    getrandom::fill(&mut pad).expect("OS randomness");
    canvas_core::csrf::mask(token, pad)
}

/// `cookies["_csrf_token"] = masked` with `authenticity_token_options`:
/// the session store's `domain` and `secure` (`httponly` only on the
/// files host, which this port doesn't serve pages for).
pub fn csrf_set_cookie(masked: &str) -> String {
    let o = options();
    let value: String = form_urlencoded::byte_serialize(masked.as_bytes()).collect();
    let domain = o.domain.as_deref().map(|d| format!("; domain={d}")).unwrap_or_default();
    let secure = if o.secure { "; secure" } else { "" };
    format!("_csrf_token={value}{domain}; path=/{secure}")
}

/// `RequestContext::Session`'s `log_session_id` cookie: secure when the
/// session cookie is, and no `samesite` (the cookie jar's default is unset).
pub fn log_session_id_cookie(sid: &str) -> String {
    let secure = if options().secure { "; secure" } else { "" };
    format!("log_session_id={sid}; path=/{secure}; httponly")
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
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
    /// `user_id`, the logged-in user's global id `load_user` stores for
    /// the request throttle.
    pub user_id: Option<String>,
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
    /// Users whose avatar this session reported (`session["reported_<id>"]`).
    pub reported_avatars: Vec<i64>,
    /// `require_terms`: every HTML GET renders `shared/terms_required`.
    pub require_terms: bool,
    /// `oauth2`: a pending OAuth2 authorization.
    pub has_oauth2: bool,
    /// `oauth2[:redirect_uri]` is the out-of-band URI.
    pub oauth2_oob: bool,
    /// `used_remember_me_token`: `require_password_session` actions send
    /// the user to log in again.
    pub used_remember_me_token: bool,
    /// `session[:locale]`, `infer_locale`'s third source.
    pub has_locale: bool,
    /// Its value: `store_session_locale` writes an available locale's name.
    pub locale: Option<String>,
    /// `browser_key`: the user agent checksum `browser_supported?` last saw.
    pub browser_key: Option<i64>,
    /// `browser_supported`, truthy or not, when the key is there.
    pub browser_supported: Option<bool>,
    /// `enrollment_uuid`: an invitation the session accepted the link to,
    /// which the dashboard lists with the user's own (a String, as
    /// `courses#show` stores it).
    pub enrollment_uuid: Option<String>,
    /// `session[:brand_config]` as `{md5:, type:}` (a theme editor preview):
    /// `Some(md5)`, the md5 itself nil for the default theme.
    pub brand_config: Option<Option<String>>,
    /// `session[:brand_config][:type] == :default` (the theme editor started
    /// from the parent theme).
    pub brand_config_default: bool,
    /// [`Session::page_state_besides_flash`], not counting a `brand_config`
    /// that [`Session::brand_config`] holds.
    pub page_state_besides_flash_and_brand: bool,
    /// `session[:microfrontend_overrides]` (app, assets URL) pairs, when
    /// it's a Hash of Strings: the layouts' override indicator.
    pub microfrontend_overrides: Vec<(String, String)>,
}

/// `SecureRandom.hex(64)`: the secret Rails stores when it boots without one.
pub fn random_secret() -> String {
    let mut b = [0u8; 64];
    getrandom::fill(&mut b).expect("OS randomness");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The `Set-Cookie` value for `raw_cookie`'s session without its `flash`
/// (`FlashHash` sweeping it), sealed the way `SessionHash::to_set_cookie` does.
pub fn without_flash(key: &CookieKey, raw_cookie: &str, now: i64) -> Option<String> {
    rewritten(key, raw_cookie, now, |entries| {
        let before = entries.len();
        entries.retain(|(k, _)| !matches!(k, Value::Str(s) if s.bytes == b"flash"));
        entries.len() != before
    })
}

/// The `Set-Cookie` value for `raw_cookie`'s session after `edit` changes its
/// entries, sealed the way `SessionHash::to_set_cookie` does. `None` when the
/// cookie doesn't open or `edit` returns false (nothing to write).
pub fn rewritten(
    key: &CookieKey,
    raw_cookie: &str,
    now: i64,
    edit: impl FnOnce(&mut Vec<(Value, Value)>) -> bool,
) -> Option<String> {
    let mut entries = entries(key, raw_cookie)?;
    if !edit(&mut entries) {
        return None;
    }
    fresh(key, now, entries)
}

/// The entries of `raw_cookie`'s session, unless it doesn't open.
pub fn entries(key: &CookieKey, raw_cookie: &str) -> Option<Vec<(Value, Value)>> {
    let opened = key.open(&rack_unescape(raw_cookie)?).ok()?;
    let Value::Hash(hash) = marshal::decode(&opened.plain).ok()? else {
        return None;
    };
    Some(hash.entries.clone())
}

/// The sealed cookie value (without `Set-Cookie` attributes) for `entries`.
pub fn seal_value(key: &CookieKey, now: i64, entries: Vec<(Value, Value)>) -> Option<String> {
    let plain = marshal::encode(&Value::Hash(std::rc::Rc::new(marshal::RHash { entries, default: None })));
    let mut iv = [0u8; 16];
    getrandom::fill(&mut iv).ok()?;
    Some(key.seal(&plain, iv, u32::try_from(now).ok()?))
}

/// The `Set-Cookie` value for a new session holding `entries`, sealed the
/// way [`rewritten`] seals one.
pub fn fresh(key: &CookieKey, now: i64, entries: Vec<(Value, Value)>) -> Option<String> {
    seal_value(key, now, entries).map(|sealed| set_cookie(&sealed))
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
        // `LoginController#new` alone reads `delegated_message`; the layout
        // ignores it and the request's sweep discards it
        if discard.contains(&k) || k == "delegated_message" {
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
/// `sessions` plugin setting when enabled, else falls back to [`expire_after()`].
pub fn expire_after_from_plugin(row: Option<(Option<String>, Option<bool>)>) -> i64 {
    let Some((Some(raw), disabled)) = row else {
        return expire_after();
    };
    if disabled.unwrap_or(false) {
        return expire_after();
    }
    let Ok(doc) = canvas_core::yaml::decode(&raw) else {
        return expire_after();
    };
    let entries = match &doc {
        canvas_core::yaml::Value::Hash(e)
        | canvas_core::yaml::Value::HashWithIndifferentAccess(e) => e,
        _ => return expire_after(),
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
        _ => expire_after(),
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
    read_with_expiry(key, raw_cookie, now, expire_after())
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
    // `used_remember_me_token` only matters to `require_password_session`
    let page_state_besides_flash = ["brand_config", "microfrontend_overrides"]
        .iter()
        .any(|k| get(k).is_some_and(|v| *v != Value::Nil))
        || (get("flash").is_some_and(|v| *v != Value::Nil) && flash.is_none());
    let brand_config = match get("brand_config") {
        Some(Value::Hash(h)) => h.entries.iter().find_map(|(k, v)| match (k, v) {
            (Value::Symbol(k), Value::Nil) if k == "md5" => Some(None),
            (Value::Symbol(k), v) if k == "md5" => text(v).map(Some),
            _ => None,
        }),
        _ => None,
    };
    let microfrontend_overrides: Option<Vec<(String, String)>> = match get("microfrontend_overrides") {
        None | Some(Value::Nil) => Some(vec![]),
        Some(Value::Hash(h)) => h
            .entries
            .iter()
            .map(|(k, v)| {
                let k = match k {
                    Value::Symbol(k) => Some(k.clone()),
                    k => text(k),
                };
                Some((k?, text(v)?))
            })
            .collect(),
        Some(_) => None,
    };
    let page_state_besides_flash_and_brand = microfrontend_overrides.is_none()
        || (get("brand_config").is_some_and(|v| *v != Value::Nil) && brand_config.is_none())
        || (get("flash").is_some_and(|v| *v != Value::Nil) && flash.is_none());
    Some(Session {
        refreshed_at: ts,
        session_id: get("session_id").and_then(text),
        credentials,
        persistence_token,
        become_user_id: get("become_user_id").and_then(id_text),
        user_id: get("user_id").and_then(id_text),
        external_login: get("cas_session").is_some_and(|v| *v != Value::Nil)
            || get("oidc_id_token_iss").is_some_and(|v| *v != Value::Nil),
        pending_otp: get("pending_otp").is_some_and(|v| !matches!(v, Value::Nil | Value::Bool(false))),
        unported_page_state: ["brand_config", "flash", "microfrontend_overrides", "require_terms", "used_remember_me_token"]
            .iter()
            .any(|k| get(k).is_some_and(|v| *v != Value::Nil)),
        flash,
        page_state_besides_flash,
        brand_config_default: match get("brand_config") {
            Some(Value::Hash(h)) => h.entries.iter().any(|(k, v)| {
                matches!((k, v), (Value::Symbol(k), Value::Symbol(t)) if k == "type" && t == "default")
            }),
            _ => false,
        },
        brand_config,
        page_state_besides_flash_and_brand,
        microfrontend_overrides: microfrontend_overrides.unwrap_or_default(),
        require_terms: get("require_terms").is_some_and(|v| !matches!(v, Value::Nil | Value::Bool(false))),
        has_oauth2: get("oauth2").is_some_and(|v| *v != Value::Nil),
        oauth2_oob: get("oauth2").is_some_and(|v| oauth2_oob(&v)),
        used_remember_me_token: get("used_remember_me_token").is_some_and(|v| !matches!(v, Value::Nil | Value::Bool(false))),
        has_locale: get("locale").is_some_and(|v| *v != Value::Nil),
        locale: get("locale").and_then(text),
        browser_key: get("browser_key").and_then(Value::as_i64),
        browser_supported: get("browser_supported").map(|v| !matches!(v, Value::Nil | Value::Bool(false))),
        enrollment_uuid: get("enrollment_uuid").and_then(text),
        reported_avatars: hash
            .entries
            .iter()
            .filter(|(_, v)| !matches!(v, Value::Nil | Value::Bool(false)))
            .filter_map(|(k, _)| match k {
                Value::Str(s) => std::str::from_utf8(&s.bytes).ok()?.strip_prefix("reported_")?.parse().ok(),
                _ => None,
            })
            .collect(),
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
        let token = crate::session::masked_csrf_token(&req.ctx.csrf.token);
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


/// `SessionToken.parse`: `JSONToken` (unpadded URL-safe base64 JSON) holding
/// the token's fields, each of the expected type.
struct SessionToken {
    created_at: i64,
    pseudonym_id: i64,
    current_user_id: Option<i64>,
    used_remember_me_token: Option<bool>,
    consent_from_mobile: Option<bool>,
    signature: String,
}

impl SessionToken {
    fn parse(raw: &str) -> Option<SessionToken> {
        use base64::Engine;
        let std = raw.replace('-', "+").replace('_', "/");
        let padded = format!("{std}{}", "=".repeat((4 - std.len() % 4) % 4));
        let bytes = base64::engine::general_purpose::STANDARD.decode(padded).ok()?;
        let v: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
        let o = v.as_object()?;
        if ["created_at", "current_user_id", "pseudonym_id", "signature", "used_remember_me_token"].iter().any(|k| !o.contains_key(*k)) {
            return None;
        }
        let opt_bool = |k: &str| match o.get(k) {
            None | Some(serde_json::Value::Null) => Some(None),
            Some(serde_json::Value::Bool(b)) => Some(Some(*b)),
            Some(_) => None,
        };
        Some(SessionToken {
            created_at: o["created_at"].as_i64()?,
            pseudonym_id: o["pseudonym_id"].as_i64()?,
            current_user_id: match &o["current_user_id"] {
                serde_json::Value::Null => None,
                v => Some(v.as_i64()?),
            },
            used_remember_me_token: opt_bool("used_remember_me_token")?,
            consent_from_mobile: opt_bool("consent_from_mobile")?,
            // `JSONToken` wraps binary strings (a hexdigest is one) as `{"_binary": base64}`
            signature: match &o["signature"] {
                serde_json::Value::String(sig) => sig.clone(),
                serde_json::Value::Object(b) if b.len() == 1 => {
                    let raw = b.get("_binary")?.as_str()?.replace('\n', "");
                    String::from_utf8(base64::engine::general_purpose::STANDARD.decode(raw).ok()?).ok()?
                }
                _ => return None,
            },
        })
    }

    /// `SessionToken#valid?`: made within 30 seconds of now and signed with
    /// one of the encryption keys (`Canvas::Security.verify_hmac_sha1`).
    fn valid(&self, keys: &[String], now: i64) -> bool {
        if (self.created_at - now).abs() > 30 {
            return false;
        }
        let mut values = vec![
            self.created_at.to_string(),
            self.pseudonym_id.to_string(),
            self.current_user_id.map(|i| i.to_string()).unwrap_or_default(),
            self.used_remember_me_token.map(|b| b.to_string()).unwrap_or_default(),
        ];
        if let Some(b) = self.consent_from_mobile {
            values.push(b.to_string());
        }
        let string = values.join("::");
        keys.iter().any(|k| canvas_core::token::hashed(&string, k) == self.signature)
    }
}

/// `ApplicationController#initiate_session_from_token`: a valid
/// `session_token` logs its pseudonym in for this browser session
/// (`PseudonymSession` with `non_explicit_session`, so no login stats) and
/// redirects without the param. `Ok(None)`: the token didn't parse or
/// validate (Rails only reports that), and the action runs.
pub(crate) async fn initiate_session_from_token(
    req: &crate::page::Req,
    raw_cookie: Option<&str>,
) -> Result<Option<axum::response::Response>, crate::api::Fallback> {
    use crate::api::Fallback;
    let Some(token) = req.params.get("session_token").and_then(SessionToken::parse) else {
        return Ok(None);
    };
    if !token.valid(&req.ctx.app.encryption_keys, req.ctx.clock.now().timestamp()) {
        return Ok(None);
    }
    if token.consent_from_mobile.is_some() {
        return Err(Fallback("session_token mobile consent"));
    }
    let pool = req.ctx.app.db.default_pool();
    let key = &req.ctx.app.cookie_key;
    let now = req.ctx.clock.now().timestamp();
    let raw_cookie = raw_cookie.filter(|_| req.ctx.session.is_some());
    let shard = canvas_db::default_shard_id(pool).await?;
    // a local id on this shard; another shard's id stays whole and finds no row
    let local = |id: i64| {
        let gid = canvas_core::id::GlobalId(id);
        if gid.shard() == 0 || gid.shard() == shard { gid.local() } else { id }
    };
    // `Pseudonym.active`; open-source `works_for_account?` is always true
    let pseudonym = canvas_db::pseudonyms::find(pool, local(token.pseudonym_id))
        .await?
        .filter(|p| p.workflow_state != "deleted");
    let current = req.ctx.login.as_ref().and_then(|l| l.pseudonym.as_ref()).map(|c| c.id);
    let login = match &pseudonym {
        Some(p) if p.suspended() || p.persistence_token.is_empty() => {
            return Err(Fallback("session_token pseudonym state"));
        }
        Some(p) if current != Some(p.id) => Some(p),
        _ => None,
    };
    let become_user = match (&pseudonym, token.current_user_id) {
        (Some(p), Some(target_raw)) => {
            let target = canvas_db::users::find(pool, local(target_raw))
                .await?
                .ok_or(Fallback("session_token target not found"))?;
            crate::auth::can_masquerade(&req.ctx, target.id, p.user_id)
                .await?
                .then_some(target_raw)
        }
        _ => None,
    };
    let (return_to, has_oauth2, cookie) = match login {
        Some(p) => {
            let mut sid = [0u8; 16];
            getrandom::fill(&mut sid).map_err(|_| Fallback("session id"))?;
            let mut iv = [0u8; 16];
            getrandom::fill(&mut iv).map_err(|_| Fallback("session iv"))?;
            token_login_cookie(
                key,
                raw_cookie,
                now,
                req.ctx.session_expire_after,
                p,
                token.used_remember_me_token == Some(true),
                become_user,
                sid,
                iv,
            )
            .ok_or(Fallback("session_token session cookie"))?
        }
        None => {
            let cookie = match become_user {
                Some(uid) => {
                    let mut iv = [0u8; 16];
                    getrandom::fill(&mut iv).map_err(|_| Fallback("session iv"))?;
                    Some(
                        token_become_cookie(key, raw_cookie, now, req.ctx.session_expire_after, uid, iv)
                            .ok_or(Fallback("session_token session cookie"))?,
                    )
                }
                None => None,
            };
            (
                None,
                raw_cookie.and_then(|c| read(key, c, now)).filter(|s| s.has_oauth2).map(|s| s.oauth2_oob),
                cookie,
            )
        }
    };
    let location = if let Some(rt) = return_to {
        if !(rt.starts_with('/') || rt.starts_with(&req.base_url())) {
            return Err(Fallback("session_token return_to"));
        }
        rt
    } else if let Some(oob) = has_oauth2 {
        // `Canvas::OAuth::Provider.confirmation_redirect`: an out-of-band
        // redirect is never authorized already, so it asks for confirmation
        if !oob {
            return Err(Fallback("session_token oauth2 confirmation"));
        }
        format!("{}/login/oauth2/confirm", req.base_url())
    } else {
        let query = req.fullpath.split_once('?').map_or("", |(_, q)| q);
        let rest = remove_query_param(query, "session_token").ok_or(Fallback("session_token query"))?;
        match rest {
            Some(q) => format!("{}{}?{q}", req.base_url(), req.path),
            None => format!("{}{}", req.base_url(), req.path),
        }
    };
    let mut res = crate::redirect::found(&location);
    if let Some(c) = cookie {
        res.headers_mut().append(
            axum::http::header::SET_COOKIE,
            axum::http::HeaderValue::from_str(&c).map_err(|_| Fallback("session cookie"))?,
        );
    }
    res.extensions_mut().insert(crate::page::FlashSwept);
    Ok(Some(res))
}

/// Whether an `oauth2` session hash's `redirect_uri` is the out-of-band URI.
fn oauth2_oob(v: &Value) -> bool {
    let Value::Hash(h) = v else { return false };
    h.entries.iter().any(|(k, v)| {
        let key = match k {
            Value::Str(s) => s.bytes.as_slice(),
            Value::Symbol(s) => s.as_bytes(),
            _ => return false,
        };
        key == b"redirect_uri" && matches!(v, Value::Str(s) if s.bytes == b"urn:ietf:wg:oauth:2.0:oob")
    })
}

/// `remove_query_params(url, name)`: `Rack::Utils.parse_query` minus `name`,
/// rebuilt by `build_query` (form encoding). `None` inside: no query left.
/// The outer `None` is a query the port doesn't rebuild (repeated keys).
fn remove_query_param(query: &str, name: &str) -> Option<Option<String>> {
    let mut seen = std::collections::HashSet::new();
    let mut out = form_urlencoded::Serializer::new(String::new());
    let mut any = false;
    for (k, v) in form_urlencoded::parse(query.replace(';', "&").as_bytes()) {
        if !seen.insert(k.to_string()) {
            return None;
        }
        if k != name {
            out.append_pair(&k, &v);
            any = true;
        }
    }
    Some(any.then(|| out.finish()))
}

/// The session `initiate_session_from_token` leaves: `return_to` taken out,
/// `reset_session_saving_keys(:oauth2)`, then the pseudonym's credentials.
/// Returns (return_to, kept an oauth2 entry, Set-Cookie value).
#[allow(clippy::too_many_arguments)]
fn token_login_cookie(
    key: &CookieKey,
    raw_cookie: Option<&str>,
    now: i64,
    expire_after: i64,
    p: &canvas_db::pseudonyms::Pseudonym,
    remember: bool,
    become_user_id: Option<i64>,
    sid: [u8; 16],
    iv: [u8; 16],
) -> Option<(Option<String>, Option<bool>, Option<String>)> {
    let old: Vec<(Value, Value)> = match raw_cookie {
        Some(raw) => {
            let opened = key.open(&rack_unescape(raw)?).ok()?;
            if opened.timestamp.is_none_or(|ts| now > i64::from(ts).saturating_add(expire_after)) {
                vec![]
            } else {
                match marshal::decode(&opened.plain).ok()? {
                    Value::Hash(h) => h.entries.clone(),
                    _ => return None,
                }
            }
        }
        None => vec![],
    };
    let get = |name: &str| {
        old.iter()
            .find(|(k, _)| matches!(k, Value::Str(s) if s.bytes == name.as_bytes()))
            .map(|(_, v)| v.clone())
    };
    let return_to = match get("return_to") {
        None | Some(Value::Nil) => None,
        Some(Value::Str(s)) => Some(String::from_utf8(s.bytes.clone()).ok()?),
        Some(_) => return None,
    };
    let text = |s: &str| Value::Str(std::rc::Rc::new(marshal::RString { bytes: s.as_bytes().to_vec(), encoding: marshal::Encoding::Utf8 }));
    let sid_hex: String = sid.iter().map(|b| format!("{b:02x}")).collect();
    let mut entries = vec![];
    let oauth2 = get("oauth2").filter(|v| *v != Value::Nil);
    let has_oauth2 = oauth2.as_ref().map(oauth2_oob);
    if let Some(v) = oauth2 {
        entries.push((text("oauth2"), v));
    }
    entries.push((text("session_id"), text(&sid_hex)));
    entries.push((text("pseudonym_credentials"), text(&p.persistence_token)));
    entries.push((text("pseudonym_credentials_id"), Value::int(p.id)));
    if remember {
        entries.push((text("used_remember_me_token"), Value::Bool(true)));
    }
    if let Some(uid) = become_user_id {
        entries.push((text("become_user_id"), Value::int(uid)));
    }
    let plain = marshal::encode(&Value::Hash(std::rc::Rc::new(marshal::RHash { entries, default: None })));
    let sealed = key.seal(&plain, iv, u32::try_from(now).ok()?);
    let cookie = set_cookie(&sealed);
    Some((return_to, has_oauth2, Some(cookie)))
}

/// Update `session[:become_user_id]` on an existing session when `session_token`
/// matches the already logged-in pseudonym.
fn token_become_cookie(
    key: &CookieKey,
    raw_cookie: Option<&str>,
    now: i64,
    expire_after: i64,
    become_user_id: i64,
    iv: [u8; 16],
) -> Option<String> {
    let mut entries: Vec<(Value, Value)> = match raw_cookie {
        Some(raw) => {
            let opened = key.open(&rack_unescape(raw)?).ok()?;
            if opened.timestamp.is_none_or(|ts| now > i64::from(ts).saturating_add(expire_after)) {
                vec![]
            } else {
                match marshal::decode(&opened.plain).ok()? {
                    Value::Hash(h) => h.entries.clone(),
                    _ => return None,
                }
            }
        }
        None => vec![],
    };
    let text = |s: &str| Value::Str(std::rc::Rc::new(marshal::RString { bytes: s.as_bytes().to_vec(), encoding: marshal::Encoding::Utf8 }));
    entries.retain(|(k, _)| !matches!(k, Value::Str(s) if s.bytes == b"become_user_id"));
    entries.push((text("become_user_id"), Value::int(become_user_id)));
    let plain = marshal::encode(&Value::Hash(std::rc::Rc::new(marshal::RHash { entries, default: None })));
    let sealed = key.seal(&plain, iv, u32::try_from(now).ok()?);
    Some(set_cookie(&sealed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_options_write_rack_attributes() {
        use canvas_core::yaml::decode;
        // `Rack::Utils.set_cookie_header` (rack 3.2.6) for each option set
        assert_eq!(StoreOptions::TEST.attrs(), "; path=/; httponly");
        let prod = StoreOptions::build(true, None).unwrap();
        assert_eq!(prod.attrs(), "; path=/; secure; httponly; samesite=none");
        let yml = decode("secure: true\ndomain: x.com\nexpire_after: 3600\nsession_store: encrypted_cookie_store\n").unwrap();
        let o = StoreOptions::build(false, Some(&yml)).unwrap();
        assert_eq!(o.attrs(), "; domain=x.com; path=/; secure; httponly");
        assert_eq!(o.expire_after, 3600);
        let o = StoreOptions::build(true, Some(&decode("domain: x.com\n").unwrap())).unwrap();
        assert_eq!(o.attrs(), "; domain=x.com; path=/; secure; httponly; samesite=none");
        let o = StoreOptions::build(true, Some(&decode(":same_site: :lax\n").unwrap())).unwrap();
        assert_eq!(o.same_site, Some("lax"));
        assert!(StoreOptions::build(false, Some(&decode("max_age: 5\n").unwrap())).is_err());
        assert!(StoreOptions::build(false, Some(&decode("key: other\n").unwrap())).is_err());
    }

    #[test]
    fn expire_after_from_plugin_parses_sessions_timeout() {
        assert_eq!(expire_after_from_plugin(None), expire_after());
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
            expire_after()
        );
        assert_eq!(
            expire_after_from_plugin(Some((Some("---\nsession_timeout: ''\n".into()), Some(false)))),
            expire_after()
        );
    }
}
