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
    /// The Redis keys a CAS or OIDC single logout sets to void this session
    /// (`cas_ticket_expired?`, `Pseudonym.oidc_session_expired?`); `None`
    /// for a session value this doesn't read as Rails does.
    pub slo_keys: Option<Vec<String>>,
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
        // Only the login actions read these flags. The layout ignores them.
        if discard.contains(&k) || matches!(k.as_str(), "delegated_message" | "logged_out") {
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
        slo_keys: slo_keys(&get),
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

/// Whether `require_reacceptance_of_terms` halts a page request:
/// `session[:require_terms]` on a GET that isn't `verified_file_request?`
/// (`files#show` with a `verifier`).
pub(crate) fn requires_terms(req: &crate::page::Req, method: &axum::http::Method) -> bool {
    let verified_file = || {
        crate::route_actions::find("GET", &req.path) == Some(("files", "show"))
            && req.params.get("verifier").is_some_and(|v| !v.trim().is_empty())
    };
    req.ctx.session.as_ref().is_some_and(|s| s.require_terms)
        && matches!(*method, axum::http::Method::GET | axum::http::Method::HEAD)
        && !verified_file()
}

/// `ApplicationController#require_reacceptance_of_terms`: an HTML GET while
/// `session[:require_terms]` is set renders `shared/terms_required` with a 401.
pub(crate) async fn terms_required(mut req: crate::page::Req) -> Result<axum::response::Response, crate::api::Fallback> {
    use crate::api::Fallback;
    use crate::page::{Page, Shell};
    if let Some(s) = req.ctx.session.as_mut() {
        s.require_terms = false;
    }
    // A route's JSON suffix overrides the browser's Accept header.
    if req.path.ends_with(".json") {
        req.html_format = false;
    }
    let shell = if req.ctx.login.is_some() {
        Shell::load_k5(&req).await?
    } else {
        Shell::load_anonymous(&req).await?
    };
    let pool = req.ctx.app.db.default_pool();
    // `terms_required?` creates the account's row when it has none; the
    // dummy root account gets none, so the view calls `terms_type` on nil
    if shell.root.id == 0 {
        return Err(Fallback::raised("ActionView::Template::Error", "undefined method 'terms_type' for nil".into()));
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
    let logo = a.path_to_asset("images/login/canvas-logo@2x.png");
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
    Ok(crate::routes::auth::login_redirect::halted_before_cache_buster(res))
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
        // `new(pseudonym_id, **rest)` refuses an unknown keyword (`ArgumentError`)
        const KNOWN: [&str; 6] =
            ["created_at", "current_user_id", "pseudonym_id", "signature", "used_remember_me_token", "consent_from_mobile"];
        if o.keys().any(|k| !KNOWN.contains(&k.as_str())) {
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
/// (`PseudonymSession` with `non_explicit_session`, so no login stats),
/// sets the masquerade and mobile-consent keys it carries, and redirects
/// without the param. `Ok(None)`: the token didn't parse or validate
/// (Rails only reports that), and the action runs.
pub(crate) async fn initiate_session_from_token(
    req: &crate::page::Req,
    parts: &axum::http::request::Parts,
) -> Result<Option<axum::response::Response>, crate::api::Fallback> {
    use crate::api::Fallback;
    use crate::routes::auth::session_cookie::{SessionHash, SessionVal};
    let Some(token) = req.params.get("session_token").and_then(SessionToken::parse) else {
        return Ok(None);
    };
    if !token.valid(&req.ctx.app.encryption_keys, req.ctx.clock.now().timestamp()) {
        return Ok(None);
    }
    let pool = req.ctx.app.db.default_pool();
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
    let mut sess = SessionHash::from_ctx(&req.ctx);
    let before = sess.entries.clone();
    let mut return_to = None;
    if let Some(p) = &pseudonym {
        if current != Some(p.id) {
            return_to = sess.delete("return_to").filter(|v| *v != SessionVal::Nil);
            sess.reset_saving_keys(&["oauth2"]);
            // Authlogic's `validate_magic_states`: `save!` raises on a
            // pseudonym that isn't active, after the session was reset
            if p.suspended() {
                let raised = Fallback::raised(
                    "Authlogic::Session::Existence::SessionInvalidError",
                    "Your session is invalid and has the following errors: Your account is not active".into(),
                );
                return raise_here(req, parts, sess, raised).await;
            }
            canvas_db::pseudonyms::record_session_login(pool, p.id, req.ctx.clock.now_naive()).await?;
            sess.set_str("pseudonym_credentials", &p.persistence_token);
            sess.set_i64("pseudonym_credentials_id", p.id);
            if token.used_remember_me_token == Some(true) {
                sess.set("used_remember_me_token", SessionVal::Bool(true));
            }
        }
        if let Some(target_raw) = token.current_user_id {
            // `User.find` raises `RecordNotFound` with the new session in place
            let Some(target) = canvas_db::users::find(pool, local(target_raw)).await? else {
                let res = if req.ctx.api {
                    crate::api::ApiError::NotFound.render(crate::api::Encoding::from_headers(&parts.headers))
                } else {
                    crate::page::error_pages::not_found_page(req, &parts.headers, None).await?
                };
                return Ok(Some(rescued_with_session(req, res, sess, Some(SessionVal::Nil))));
            };
            if crate::auth::can_masquerade(&req.ctx, target.id, p.user_id).await? {
                sess.set_i64("become_user_id", target_raw);
            }
        }
        if let Some(consent) = token.consent_from_mobile {
            sess.set("is_mobile_webview", SessionVal::Bool(true));
            sess.set("mobile_cookie_consent", SessionVal::Bool(consent));
        }
    }
    let base = req.base_url();
    let location: Result<Vec<u8>, Fallback> = async {
        let location: Vec<u8> = if let Some(rt) = return_to {
            // `redirect_to return_to` (Canvas leaves `raise_on_open_redirects` off)
            let SessionVal::Str(bytes, _) = rt else {
                return Err(Fallback::raised("NoMethodError", format!("undefined method 'to_model' for {}", session_receiver(&rt))));
            };
            let url = String::from_utf8_lossy(&bytes);
            crate::redirect::location(&base, &url).into_bytes()
        } else if let Some(oauth2) = sess.get("oauth2").filter(|v| **v != SessionVal::Nil).cloned() {
            let Some(p) = &pseudonym else {
                return Err(Fallback::nil_method("user"));
            };
            crate::routes::auth::oauth2::confirmation_redirect_after_login(&req.ctx, &mut sess, &oauth2, p.user_id, &base)
                .await?
                .into_bytes()
        } else {
            remove_query_params(&format!("{base}{}", req.fullpath), "session_token")?.into_bytes()
        };
        // `_compute_redirect_to_location` drops NUL, CR and LF; what's left
        // must be a header value
        let location: Vec<u8> = location.into_iter().filter(|b| !matches!(b, 0 | b'\r' | b'\n')).collect();
        if location.iter().any(|b| matches!(b, 0..=8 | 0x0a..=0x1f)) {
            return Err(Fallback::raised(
                "ActionController::Redirecting::UnsafeRedirectError",
                format!(
                    "The redirect URL {} contains one or more illegal HTTP header field character. Set of legal characters defined in https://datatracker.ietf.org/doc/html/rfc7230#section-3.2.6",
                    String::from_utf8_lossy(&location)
                ),
            ));
        }
        Ok(location)
    }
    .await;
    // a raise from here on renders on this request, with the new session:
    // the exception page's own filters would run this one again
    let location = match location {
        Ok(l) => l,
        Err(f) if f.0 == Fallback::RAISED.0 => return raise_here(req, parts, sess, f).await,
        Err(f) => return Err(f),
    };
    let mut res = crate::redirect::found("");
    match axum::http::HeaderValue::from_bytes(&location) {
        Ok(v) => {
            res.headers_mut().insert(axum::http::header::LOCATION, v);
        }
        // DEL: Rack sends it, the header type can't hold it
        Err(_) => return raise_here(req, parts, sess, Fallback::raised("ArgumentError", "invalid header value".into())).await,
    }
    if sess.entries != before {
        let cookie = sess.to_set_cookie(&req.ctx.app.cookie_key, req.ctx.clock.now().timestamp());
        res.headers_mut().append(axum::http::header::SET_COOKIE, cookie);
    } else if req.ctx.session.is_none()
        && let Some(rc) = parts.extensions.get::<crate::request_context::RequestContext>()
    {
        // a new session never written has no id to log
        rc.forget_session_id();
    }
    res.extensions_mut().insert(crate::page::FlashSwept);
    Ok(Some(res))
}

/// The noted raise rendered on this request (the exception page's own
/// filters would run `initiate_session_from_token` again), with `sess`
/// saved as the rescue leaves it.
async fn raise_here(
    req: &crate::page::Req,
    parts: &axum::http::request::Parts,
    sess: crate::routes::auth::session_cookie::SessionHash,
    raised: crate::api::Fallback,
) -> Result<Option<axum::response::Response>, crate::api::Fallback> {
    let res = match crate::after_write::page_raise(parts).filter(|_| !parts.uri.path().starts_with("/api/")) {
        Some(raise) => crate::page::error_pages::committed_error(req.ctx.clone(), parts, &[], raise).await?,
        None if raised.0 == crate::api::Fallback::RAISED.0 => {
            crate::after_write::respond(&req.ctx.app, parts, axum::body::Body::empty()).await
        }
        None => return Err(raised),
    };
    Ok(Some(rescued_with_session(req, res, sess, None)))
}

/// How Ruby's `NoMethodError` names a session value.
fn session_receiver(v: &crate::routes::auth::session_cookie::SessionVal) -> &'static str {
    use crate::routes::auth::session_cookie::SessionVal;
    match v {
        SessionVal::Nil => "nil",
        SessionVal::Bool(true) => "true",
        SessionVal::Bool(false) => "false",
        SessionVal::Int(_) => "an instance of Integer",
        SessionVal::Float(_) => "an instance of Float",
        SessionVal::Str(..) => "an instance of String",
        SessionVal::Symbol(_) => "an instance of Symbol",
        SessionVal::Array(_) => "an instance of Array",
        SessionVal::Hash(..) => "an instance of Hash",
        SessionVal::Time(..) => "an instance of Time",
    }
}

/// The rescue page for an exception `initiate_session_from_token` raised
/// after it changed the session: Rails renders the page for the user it
/// loaded first, and the response stores the changed session with the
/// rescue's `last_error_id` (`Some`: the value the rescue sets itself).
fn rescued_with_session(
    req: &crate::page::Req,
    mut res: axum::response::Response,
    mut sess: crate::routes::auth::session_cookie::SessionHash,
    last_error_id: Option<crate::routes::auth::session_cookie::SessionVal>,
) -> axum::response::Response {
    use crate::routes::auth::session_cookie::SessionHash;
    use axum::http::header::{COOKIE as COOKIE_HEADER, SET_COOKIE};
    let key = &req.ctx.app.cookie_key;
    let now = req.ctx.clock.now().timestamp();
    let cookies: Vec<axum::http::HeaderValue> = res.headers().get_all(SET_COOKIE).iter().cloned().collect();
    res.headers_mut().remove(SET_COOKIE);
    let mut from_rescue = None;
    for c in cookies {
        let Some(raw) = c.to_str().ok().and_then(|v| v.split(';').next()).and_then(|v| v.strip_prefix(&format!("{COOKIE}=")))
        else {
            res.headers_mut().append(SET_COOKIE, c);
            continue;
        };
        let mut h = axum::http::HeaderMap::new();
        if let Ok(v) = axum::http::HeaderValue::from_str(&format!("{COOKIE}={raw}")) {
            h.insert(COOKIE_HEADER, v);
        }
        from_rescue = SessionHash::from_headers_with_expiry(key, &h, now, req.ctx.session_expire_after).get("last_error_id").cloned();
    }
    if let Some(id) = last_error_id.or(from_rescue) {
        sess.set("last_error_id", id);
    }
    sess.delete("flash");
    res.headers_mut().append(SET_COOKIE, sess.to_set_cookie(key, now));
    res.extensions_mut().insert(crate::page::FlashSwept);
    res
}

/// `remove_query_params(url, name)`: `URI.parse(url)`, then the query
/// through `Rack::Utils.parse_query` minus `name` and back through
/// `build_query`; no query left drops the `?`.
fn remove_query_params(url: &str, name: &str) -> Result<String, crate::api::Fallback> {
    use crate::api::Fallback;
    let (head, query) = match url.split_once('?') {
        Some((h, q)) => (h, Some(q)),
        None => (url, None),
    };
    // Ruby 3.4's RFC 3986 parser: the path takes only its own characters,
    // the query almost anything ASCII
    let path = head.splitn(4, '/').nth(3).unwrap_or("");
    let path_ok = {
        let b = path.as_bytes();
        let mut i = 0;
        let mut ok = true;
        while i < b.len() {
            match b[i] {
                b'%' if b.get(i + 1).is_some_and(u8::is_ascii_hexdigit) && b.get(i + 2).is_some_and(u8::is_ascii_hexdigit) => i += 2,
                b'!' | b'$' | b'&'..=b'.' | b'0'..=b';' | b'=' | b'@'..=b'Z' | b'_' | b'a'..=b'z' | b'~' | b'/' => {}
                _ => ok = false,
            }
            i += 1;
        }
        ok
    };
    if !url.is_ascii() {
        return Err(Fallback::raised("URI::InvalidURIError", format!("URI must be ascii only {}", crate::api::raised::ruby_inspect_str(url))));
    }
    if !path_ok {
        return Err(Fallback::raised("URI::InvalidURIError", format!("bad URI (is not URI?): {}", crate::api::raised::ruby_inspect_str(url))));
    }
    let Some(query) = query else { return Ok(url.to_string()) };
    // `parse_query`: `&` (and the spaces after it) separates, `+` and
    // `%XX` decode, a repeated key gathers its values in first-seen order
    let unescape = |s: &str| -> Result<Vec<u8>, Fallback> {
        let b = s.as_bytes();
        let mut out = Vec::with_capacity(b.len());
        let mut i = 0;
        while i < b.len() {
            match b[i] {
                b'+' => out.push(b' '),
                b'%' => {
                    let hex = s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok().filter(|_| h.bytes().all(|c| c.is_ascii_hexdigit())));
                    let Some(v) = hex else {
                        return Err(Fallback::raised("ArgumentError", format!("invalid %-encoding ({s})")));
                    };
                    out.push(v);
                    i += 2;
                }
                c => out.push(c),
            }
            i += 1;
        }
        Ok(out)
    };
    let mut params: Vec<(Vec<u8>, Vec<Option<Vec<u8>>>)> = Vec::new();
    for pair in query.split('&') {
        let pair = pair.trim_start_matches(' ');
        if pair.is_empty() {
            continue;
        }
        let (k, v) = match pair.split_once('=') {
            Some((k, v)) => (unescape(k)?, Some(unescape(v)?)),
            None => (unescape(pair)?, None),
        };
        match params.iter_mut().find(|(key, _)| *key == k) {
            Some((_, values)) => values.push(v),
            None => params.push((k, vec![v])),
        }
    }
    params.retain(|(k, _)| k != name.as_bytes());
    if params.is_empty() {
        return Ok(head.to_string());
    }
    // `escape`: `URI.encode_www_form_component` of the bytes
    let escape = |b: &[u8]| -> String {
        b.iter()
            .map(|&c| match c {
                b' ' => "+".to_string(),
                b'*' | b'-' | b'.' | b'0'..=b'9' | b'A'..=b'Z' | b'_' | b'a'..=b'z' => (c as char).to_string(),
                c => format!("%{c:02X}"),
            })
            .collect()
    };
    let built: Vec<String> = params
        .iter()
        .flat_map(|(k, values)| {
            values.iter().map(move |v| match v {
                Some(v) => format!("{}={}", escape(k), escape(v)),
                None => escape(k),
            })
        })
        .collect();
    Ok(format!("{head}?{}", built.join("&")))
}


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

/// `ActiveSupport::Cache.expand_cache_key(v)` (and `to_s`) for a JSON claim:
/// nil is empty, a hash or an array its `to_param`.
pub(crate) fn cache_param(v: &serde_json::Value) -> String {
    use serde_json::Value;
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => crate::api::params::ruby_num_to_s(&n.to_string()),
        Value::Array(a) => a.iter().map(cache_param).collect::<Vec<_>>().join("/"),
        Value::Object(o) => o.iter().map(|(k, v)| format!("{k}/{}", cache_param(v))).collect::<Vec<_>>().join("/"),
    }
}

pub(crate) fn oidc_session_key(iss: &str, kind: &str, value: &str) -> String {
    use sha2::Digest;
    let digest = sha2::Sha512::digest(format!("{iss}/{kind}/{value}").as_bytes());
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("oidc_session_slo/{hex}")
}

/// `session[:cas_session]`'s `cas_session_slo:<ticket>` and the OIDC
/// `oidc_session_slo/<sha512>` keys for `iss` with `sub` and `sid`.
fn slo_keys<'a>(get: &dyn Fn(&str) -> Option<&'a Value>) -> Option<Vec<String>> {
    use crate::routes::auth::session_cookie::{SessionVal, session_val_to_json};
    let param = |name: &str| -> Option<Option<String>> {
        match get(name) {
            None | Some(Value::Nil) | Some(Value::Bool(false)) => Some(None),
            Some(Value::Str(s)) => String::from_utf8(s.bytes.clone()).ok().map(Some),
            Some(v) => session_val_to_json(&SessionVal::from_marshal(v)).map(|v| Some(cache_param(&v))),
        }
    };
    let mut keys = Vec::new();
    if let Some(ticket) = param("cas_session")? {
        keys.push(format!("cas_session_slo:{ticket}"));
    }
    if let Some(iss) = param("oidc_id_token_iss")? {
        if let Some(sub) = param("oidc_id_token_sub")? {
            keys.push(oidc_session_key(&iss, "sub", &sub));
        }
        if let Some(sid) = param("oidc_id_token_sid")? {
            keys.push(oidc_session_key(&iss, "sid", &sid));
        }
    }
    Some(keys)
}
