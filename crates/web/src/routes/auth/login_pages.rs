//! HTML pages for `Login::CanvasController#new` and `OAuth2ProviderController#confirm`:
//! - `GET /login/canvas`
//! - `GET /login/canvas/forgot-password`
//! - `GET /login/canvas/register`
//! - `GET /login/canvas/register/student`
//! - `GET /login/canvas/register/parent`
//! - `GET /login/canvas/register/teacher`
//! - `GET /login/oauth2/confirm`
//!
//! Security-sensitive endpoints: every Rails `before_action` and authorization
//! check is ported before any rendering path:
//! - `validate_auth_type` (active `canvas` auth provider required on domain root account, else 404)
//! - `forbid_on_files_domain`
//! - `fix_ms_office_redirects` / `mobile_device?`
//! - BREACH-masked `_csrf_token` cookie + hidden `authenticity_token`
//! - `OAuth2ProviderController#confirm`: `require_user`, `session[:oauth2]` presence,
//!   `can_issue_token?(current_user, logged_in_user)`, fresh 48-hex `custom_csrf_token`
//!   persisted into `_normandy_session`, and `oauth2_deny_post` enforcement.

use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use canvas_core::csrf;
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::auth_rows::{self as db, AuthAccountRow, AuthProviderRow};
use canvas_policy::ids::AccountId;
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::{Fallback, Params};
use crate::ctx::{Ctx, CtxError};
use crate::page::{self, Page, Req, Shell, assets};
use crate::proxy;
use crate::redirect;
use crate::routes::auth::crypto::{random_bytes, random_hex};
use crate::routes::auth::oauth2;
use crate::routes::auth::session_cookie::{
    SessionHash, SessionVal, cookie_raw, fresh_csrf_cookie, hash_get, hash_get_str,
    hash_get_vec_str,
};
use crate::routes::auth::tokens;
use crate::routes::auth::{
    Outcome, account_setting_bool, account_setting_str, eval_policy, parse_local_id,
};

const INSTRUCTURE_LOGO_SVG: &str =
    include_str!("../../../../../../app/views/login/canvas/_instructure_logo.svg");

const SVG_ICON_APPLE: &str =
    include_str!("../../../../../../app/views/shared/svg/_svg_icon_apple.svg");
const SVG_ICON_CLEVER: &str =
    include_str!("../../../../../../app/views/shared/svg/_svg_icon_clever.svg");
const SVG_ICON_FACEBOOK: &str =
    include_str!("../../../../../../app/views/shared/svg/_svg_icon_facebook.svg");
const SVG_ICON_GITHUB: &str =
    include_str!("../../../../../../app/views/shared/svg/_svg_icon_github.svg");
const SVG_ICON_GOOGLE: &str =
    include_str!("../../../../../../app/views/shared/svg/_svg_icon_google.svg");
const SVG_ICON_LINKEDIN: &str =
    include_str!("../../../../../../app/views/shared/svg/_svg_icon_linkedin.svg");
const SVG_ICON_MICROSOFT: &str =
    include_str!("../../../../../../app/views/shared/svg/_svg_icon_microsoft.svg");

pub async fn canvas_new(State(app): State<AppState>, req: Request) -> Response {
    provider_new(app, req, "canvas").await
}

/// `Login::LdapController` is `Login::CanvasController`: the same page,
/// behind an active `ldap` provider.
pub async fn ldap_new(State(app): State<AppState>, req: Request) -> Response {
    provider_new(app, req, "ldap").await
}

async fn provider_new(app: AppState, mut req: Request, auth_type: &'static str) -> Response {
    // a login controller's `new` keeps going after `invalidate_session`
    req.extensions_mut().insert(crate::ctx::AllowVoidedSession);
    let (parts, body) = req.into_parts();
    let ctx = match Ctx::build(&app, &parts).await {
        Ok(c) => c,
        Err(CtxError::Unsupported(why)) => {
            return proxy::forward_parts(&app, parts, body, why).await;
        }
        Err(e) => return e.into_response(),
    };
    let parts_for_fallback = parts.clone();
    match canvas_new_action(ctx, parts, auth_type).await {
        Ok(res) => res,
        Err(Fallback(why)) => proxy::forward_parts(&app, parts_for_fallback, body, why).await,
    }
}

pub async fn oauth2_confirm(State(app): State<AppState>, req: Request) -> Response {
    let cookie_hdr = req.headers().get(header::COOKIE).cloned();
    page::serve(app, req, move |r| oauth2_confirm_page(r, cookie_hdr)).await
}

pub(super) fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

fn auth_type_display_name(auth_type: &str) -> &'static str {
    match auth_type {
        "apple" => "Apple",
        "canvas" => "Canvas",
        "cas" => "CAS",
        "clever" => "Clever",
        "facebook" => "Facebook",
        "github" => "GitHub",
        "google" => "Google",
        "ldap" => "LDAP",
        "linkedin" => "LinkedIn",
        "microsoft" => "Microsoft",
        "openid_connect" => "OpenID Connect",
        "saml" => "SAML",
        "saml_idp_discovery" => "SAML IdP Discovery",
        _ => "SSO",
    }
}

fn auth_type_svg(auth_type: &str) -> Option<&'static str> {
    match auth_type {
        "apple" => Some(SVG_ICON_APPLE),
        "clever" => Some(SVG_ICON_CLEVER),
        "facebook" => Some(SVG_ICON_FACEBOOK),
        "github" => Some(SVG_ICON_GITHUB),
        "google" => Some(SVG_ICON_GOOGLE),
        "linkedin" => Some(SVG_ICON_LINKEDIN),
        "microsoft" => Some(SVG_ICON_MICROSOFT),
        _ => None,
    }
}

fn ensure_csrf_token(headers: &HeaderMap) -> (String, Option<HeaderValue>) {
    if let Some(raw_cookie) = cookie_raw(headers, "_csrf_token")
        && let Some(raw) = csrf::unmask(raw_cookie)
    {
        return (csrf::mask(&raw, random_bytes()), None);
    }
    let (raw, set_cookie) = fresh_csrf_cookie();
    let masked = csrf::mask(&raw, random_bytes());
    (masked, Some(set_cookie))
}

/// Extract password policy subset matching `NewLoginHelper#password_policy`.
fn extract_password_policy(settings_yaml: Option<&str>) -> Value {
    let mut out = Map::new();
    out.insert("minimum_character_length".into(), json!("8"));
    if let Some(raw) = settings_yaml
        && let Ok(Yaml::Hash(entries) | Yaml::HashWithIndifferentAccess(entries)) = yaml::decode(raw)
    {
        for (k, v) in entries {
            if matches!(&k, Yaml::Symbol(s) | Yaml::Str(s) if s == "password_policy")
                && let Yaml::Hash(pp) | Yaml::HashWithIndifferentAccess(pp) = v
            {
                for (pk, pv) in pp {
                    let key = match &pk {
                        Yaml::Symbol(s) | Yaml::Str(s) => s.as_str(),
                        _ => continue,
                    };
                    if matches!(
                        key,
                        "minimum_character_length"
                            | "require_number_characters"
                            | "require_symbol_characters"
                    ) {
                        match pv {
                            Yaml::Nil => {
                                out.remove(key);
                            }
                            Yaml::Bool(b) => {
                                out.insert(key.into(), Value::Bool(b));
                            }
                            Yaml::Int(n) => {
                                out.insert(key.into(), json!(n));
                            }
                            Yaml::Str(s) => {
                                out.insert(key.into(), Value::String(s));
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
    }
    Value::Object(out)
}

/// `Login::CanvasController#new` (HTML)
async fn canvas_new_action(ctx: Ctx, parts: axum::http::request::Parts, auth_type: &'static str) -> Outcome {
    if !ctx.app.test_mode {
        return Err(Fallback("login/canvas outside test mode"));
    }
    let accept = header_str(&parts.headers, "accept").unwrap_or("*/*");
    // `BROWSER_LIKE_ACCEPTS`: a list holding `*/*` is read as HTML
    let browser_like = accept.split(',').count() > 1 && accept.split(',').any(|a| a.trim().starts_with("*/*"));
    if !(accept.contains("text/html") || accept.starts_with("*/*") || browser_like)
        || parts.uri.path().ends_with(".json")
    {
        return Err(Fallback("non-HTML format on login/canvas"));
    }
    if ctx.session.as_ref().is_some_and(|s| s.pending_otp) {
        return crate::routes::auth::otp::pending_otp(&ctx, &parts).await;
    }
    // `require_reacceptance_of_terms`, then `initiate_session_from_token`
    if ctx.session.as_ref().is_some_and(|s| s.require_terms) {
        return crate::session::terms_required(crate::page::Req::from_parts(ctx, &parts)).await;
    }
    let params = Params::from_query(parts.uri.query().unwrap_or(""));
    if params.get("session_token").is_some() {
        let cookie = super::session_cookie::cookie_raw(&parts.headers, crate::session::COOKIE).map(str::to_string);
        let r = crate::page::Req::from_parts(ctx.clone(), &parts);
        if let Some(res) = crate::session::initiate_session_from_token(&r, cookie.as_deref()).await? {
            return Ok(res);
        }
    }

    // `forbid_on_files_domain`: never a files host (see `login.rs`)

    let pool = ctx.app.db.default_pool();
    if canvas_db::settings::get(pool, "deferred_js_bundles")
        .await?
        .is_some_and(|v| !v.is_empty())
    {
        return Err(Fallback("deferred_js_bundles"));
    }

    let root_id = ctx.domain_root_account.id;
    let site_admin_id = canvas_db::accounts::special(pool, "site_admin")
        .await
        .map_err(crate::api::raised::db_err)?
        .map(|a| a.id);

    // SECURITY: `before_action :validate_auth_type`
    // `@domain_root_account.authentication_providers.where(auth_type: <controller>).active.take!`
    let aac = db::find_active_auth_provider_by_type(pool, root_id, auth_type)
        .await
        .map_err(crate::api::raised::db_err)?;
    // the page reads the canvas provider (`Account#canvas_authentication_provider`)
    let canvas_ap = match (aac.is_some(), auth_type) {
        (_, "canvas") => aac,
        (false, _) => None,
        (true, _) => Some(
            db::find_active_auth_provider_by_type(pool, root_id, "canvas")
                .await
                .map_err(crate::api::raised::db_err)?
                .ok_or(Fallback("login/ldap without a canvas provider"))?,
        ),
    };
    let Some(canvas_ap) = canvas_ap else {
        // `take!` raises RecordNotFound: the 404 page
        return super::login::not_found_page(ctx, &parts).await;
    };
    // `fix_ms_office_redirects`
    if super::login_redirect::ms_office(header_str(&parts.headers, "user-agent")) {
        return Ok(super::login_redirect::ms_office_page(&ctx));
    }

    let Some(root_row) = db::find_account(pool, root_id)
        .await
        .map_err(crate::api::raised::db_err)?
    else {
        return Err(Fallback("missing domain root account"));
    };

    // Check incoming session flash & `used_remember_me_token`
    let now_ts = ctx.clock.now().timestamp();
    let mut outgoing_session_cookie: Option<HeaderValue> = None;
    let mut used_remember_me = false;
    let mut logged_out_flash = false;
    let mut flash_notices = Vec::new();
    if ctx.voided_session {
        let cookie_key = &ctx.app.cookie_key;
        // `invalidate_session` (`destroy_session`): a fresh session
        if super::session_cookie::has_remember_me_cookie(&parts.headers) {
            return Err(Fallback("voided session with remember me"));
        }
        outgoing_session_cookie = Some(SessionHash::default().to_set_cookie(cookie_key, now_ts));
    } else {
        let cookie_key = &ctx.app.cookie_key;
        let mut sess = SessionHash::from_headers_with_expiry(
            cookie_key,
            &parts.headers,
            now_ts,
            ctx.session_expire_after,
        );
        used_remember_me = matches!(sess.get("used_remember_me_token"), Some(SessionVal::Bool(true)));
        if let Some(flash) = sess.get("flash").cloned() {
            let Some((notices, lo)) = extract_flash_notices(&flash) else {
                return Err(Fallback("login/canvas incoming session flash"));
            };
            flash_notices = notices;
            logged_out_flash = lo;
            sess.delete("flash");
            outgoing_session_cookie = Some(sess.to_set_cookie(cookie_key, now_ts));
        }
    }
    if let Some(msg) = params.get("message") {
        flash_notices.retain(|n| n.get("type").and_then(Value::as_str) != Some("error"));
        flash_notices.insert(0, json!({ "type": "error", "content": msg, "icon": "warning" }));
    }
    if params.get("password_changed") == Some("1") {
        flash_notices.retain(|n| n.get("type").and_then(Value::as_str) != Some("success"));
        flash_notices.push(json!({ "type": "success", "content": "Your password has been changed.", "icon": "check" }));
    }

    // Feature flags on domain root account & site admin
    let mut acc_ids = vec![root_id];
    if let Some(sa) = site_admin_id {
        acc_ids.push(sa);
    }
    let (new_login_ui, default_recaptcha, _custom_labels_flag, confetti_branding, discovery_allowed) =
        eval_policy(&ctx, &[], &acc_ids, |p| {
            let root = AccountId(root_id);
            let new_ui = p.feature_enabled(root, "login_registration_ui_identity");
            let recaptcha = site_admin_id
                .is_some_and(|sa| p.feature_enabled(AccountId(sa), "default_recaptcha_registration_enable"));
            let custom_labels = site_admin_id
                .is_some_and(|sa| p.feature_enabled(AccountId(sa), "new_login_ui_custom_labels"));
            let confetti = site_admin_id
                .is_some_and(|sa| p.feature_enabled(AccountId(sa), "confetti_branding"));
            let disc = p.feature_enabled(root, "native_discovery_page");
            (new_ui, recaptcha, custom_labels, confetti, disc)
        })
        .await?;

    // If reCAPTCHA is enabled on self-registration, fall back to Rails (needs credentials)
    let captcha_enabled = serde_json::from_str::<Value>(&canvas_ap.settings)
        .ok()
        .and_then(|v| v.get("enable_captcha").and_then(Value::as_bool));
    let self_reg_captcha = match captcha_enabled {
        Some(b) => b,
        None => default_recaptcha,
    };
    if self_reg_captcha {
        return Err(Fallback("login/canvas recaptcha enabled"));
    }


    let all_aps = db::list_active_auth_providers(pool, root_id)
        .await
        .map_err(crate::api::raised::db_err)?;
    let aacs_with_buttons: Vec<&AuthProviderRow> = all_aps
        .iter()
        .filter(|ap| {
            ap.auth_type
                .as_deref()
                .is_some_and(|t| auth_type_svg(t).is_some())
        })
        .collect();

    let a = assets::get().map_err(Fallback)?;
    let shard = canvas_db::default_shard_id(pool)
        .await
        .map_err(crate::api::raised::db_err)?;
    let (_, csrf_set_cookie) = ensure_csrf_token(&parts.headers);

    let host = header_str(&parts.headers, "host").unwrap_or("localhost");
    let scheme = header_str(&parts.headers, "x-forwarded-proto").unwrap_or("http");
    let base_url = format!("{scheme}://{host}");
    let default_host = header_str(&parts.headers, "x-canvas-test-host")
        .filter(|s| !s.is_empty())
        .unwrap_or(host);

    let allow_robot_indexing =
        account_setting_bool(root_row.settings.as_deref(), "enable_search_indexing", false)
            && !account_setting_bool(
                root_row.settings.as_deref(),
                "disable_login_search_indexing",
                false,
            );
    let login_handle_name = account_setting_str(root_row.settings.as_deref(), "login_handle_name")
        .filter(|s| !s.trim().is_empty());
    let enable_course_catalog =
        account_setting_bool(root_row.settings.as_deref(), "enable_course_catalog", false);
    let previewing = params
        .get("previewing_from_themeeditor")
        .is_some_and(|s| s.eq_ignore_ascii_case("true"));
    let self_reg_type: Option<&str> = if canvas_ap.jit_provisioning {
        match canvas_ap.auth_filter.as_deref() {
            Some("all") => Some("all"),
            Some("observer") => Some("observer"),
            _ => None,
        }
    } else {
        None
    };

    // the classic page posts to the controller's own path, which the port
    // renders for Canvas only; the new UI reads it from `window.location`
    if auth_type != "canvas" && !new_login_ui {
        return Err(Fallback("login/ldap classic page"));
    }
    if new_login_ui {
        if allow_robot_indexing {
            return Err(Fallback("new login page with robot indexing"));
        }
        let mut req = Req::from_parts(ctx, &parts);
        // the bare layout renders no flash; the handler's own session write sweeps it
        if let Some(sess) = req.ctx.session.as_mut() {
            sess.flash = None;
            sess.page_state_besides_flash = false;
            sess.page_state_besides_flash_and_brand = false;
        }
        let shell = if req.ctx.login.is_some() { Shell::load(&req).await? } else { Shell::load_anonymous(&req).await? };
        let pool = req.ctx.app.db.default_pool();
        let content = render_new_login_html(
            pool,
            a,
            shard,
            &root_row,
            &aacs_with_buttons,
            &params,
            &base_url,
            default_host,
            allow_robot_indexing,
            login_handle_name.as_deref().unwrap_or("Email"),
            enable_course_catalog,
            previewing,
            self_reg_type,
            confetti_branding,
            discovery_allowed,
            &flash_notices,
            shell.brand.as_ref(),
            _custom_labels_flag,
        )
        .await?;
        let page = Page {
            title: Some("Log in to Canvas".into()),
            content,
            bare: true,
            js_env_from_view: true,
            // `@headers = false`: no navigation_header bundle
            no_headers: true,
            ..Page::default()
        };
        let mut res = page::render(&req, &shell, page).await?;
        let h = res.headers_mut();
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache, no-store, max-age=0, must-revalidate"));
        h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("SAMEORIGIN"));
        if let Some(c) = csrf_set_cookie {
            // a rotated token replaces the layout's masked copy
            let keep: Vec<HeaderValue> = h
                .get_all(header::SET_COOKIE)
                .iter()
                .filter(|v| !v.to_str().is_ok_and(|v| v.starts_with("_csrf_token=")))
                .cloned()
                .collect();
            h.remove(header::SET_COOKIE);
            for v in keep {
                h.append(header::SET_COOKIE, v);
            }
            h.append(header::SET_COOKIE, c);
        }
        if let Some(c) = outgoing_session_cookie {
            h.append(header::SET_COOKIE, c);
        }
        return Ok(res);
    }
    // `maybe_render_mobile_login`
    if super::mobile_login::mobile_device(&parts.headers, params.get("mobile").is_some()) {
        if self_reg_type == Some("observer") {
            return Err(Fallback("mobile login observer coenrollment banner"));
        }
        // `url_for(action: :create).merge(params.slice(:id))`
        if params.get("id").is_some() {
            return Err(Fallback("mobile login form with an id"));
        }
        let mut req = Req::from_parts(ctx, &parts);
        req.ctx.localized = true;
        // the layout renders no flash; the handler's own session write sweeps it
        if let Some(sess) = req.ctx.session.as_mut() {
            sess.flash = None;
            sess.page_state_besides_flash = false;
            sess.page_state_besides_flash_and_brand = false;
        }
        let shell = if req.ctx.login.is_some() { Shell::load(&req).await? } else { Shell::load_anonymous(&req).await? };
        let csrf = req.ctx.csrf.protect.then(|| {
            let mut pad = [0u8; 32];
            let _ = getrandom::fill(&mut pad);
            canvas_core::csrf::mask(&req.ctx.csrf.token, pad)
        });
        let forgot_password_url = if params.get("canvas_login").is_some_and(|v| !v.trim().is_empty()) {
            None
        } else {
            account_setting_str(root_row.settings.as_deref(), "change_password_url").filter(|s| !s.is_empty())
        };
        // `customized_login_handle_name`: the setting, else "Login" when the
        // first active provider is a delegated one
        let delegated = all_aps
            .first()
            .and_then(|ap| ap.auth_type.as_deref())
            .is_some_and(|t| !matches!(t, "canvas" | "ldap"));
        let form = super::mobile_login::Form {
            login_handle_name: login_handle_name.as_deref().unwrap_or(if delegated { "Login" } else { "Email" }),
            unique_id: params.get("login_hint").or(params.get("pseudonym_session[unique_id]")).unwrap_or_default(),
            forgot_password_url: forgot_password_url.as_deref(),
            self_registration: canvas_ap.jit_provisioning,
            csrf: csrf.as_deref(),
        };
        let mut res = super::mobile_login::render(&req, &shell, &form).await?;
        match outgoing_session_cookie {
            Some(c) => {
                res.headers_mut().append(header::SET_COOKIE, c);
            }
            // the layout never loads the session: no new session id to log
            None if req.ctx.session_cookie.is_none() => {
                if let Some(rc) = &req.ctx.request_context {
                    rc.forget_session_id();
                }
            }
            None => {}
        }
        return Ok(res);
    }
    // Classic login page (`login/canvas/new.html.erb`) in the application
    // layout with `@headers = false`
    if self_reg_type == Some("observer") {
        return Err(Fallback("classic login observer coenrollment banner"));
    }
    if allow_robot_indexing {
        return Err(Fallback("classic login page with robot indexing"));
    }
    let mut req = Req::from_parts(ctx, &parts);
    req.ctx.localized = true;
    // the handler's own session write sweeps the flash; the layout prints
    // the notices built above
    if let Some(sess) = req.ctx.session.as_mut() {
        sess.flash = None;
        sess.page_state_besides_flash = false;
        sess.page_state_besides_flash_and_brand = false;
    }
    let shell = if req.ctx.login.is_some() { Shell::load(&req).await? } else { Shell::load_anonymous(&req).await? };
    // `login/shared/_header_logo`: `brand_variable("ic-brand-Login-logo")`,
    // its alt text the root's name when the brand changed the logo
    let (logo_url, logo_alt) = match shell.brand.as_ref().and_then(|b| b.value("ic-brand-Login-logo")) {
        None | Some("login/canvas-logo.svg") => (
            a.url_for("images/login/canvas-logo.svg").ok_or(Fallback("login logo asset"))?,
            crate::i18n::t_inferred(&shell.locale, "Canvas by Instructure", &[]),
        ),
        Some(u) if u.starts_with("http://") || u.starts_with("https://") || u.starts_with('/') => {
            (u.to_string(), root_row.name.clone().unwrap_or_default())
        }
        Some(_) => return Err(Fallback("login logo brand asset")),
    };
    let form_csrf = req.ctx.csrf.protect.then(|| {
        let mut pad = [0u8; 32];
        let _ = getrandom::fill(&mut pad);
        canvas_core::csrf::mask(&req.ctx.csrf.token, pad)
    });
    let content = render_classic_login_content(
        req.ctx.app.db.default_pool(),
        &root_row,
        &aacs_with_buttons,
        &params,
        default_host,
        &login_handle_name.unwrap_or_else(|| {
            crate::i18n::t(&shell.locale, "authentication_provider.default_login_handle_name", "Email", &[])
        }),
        enable_course_catalog,
        previewing,
        self_reg_type,
        used_remember_me,
        logged_out_flash,
        &logo_url,
        &logo_alt,
        form_csrf.as_deref(),
        &shell.locale,
    )
    .await?;
    let mut flash_now = vec![];
    for n in &flash_notices {
        let key = match n.get("type").and_then(Value::as_str) {
            Some("error") => "error",
            Some("warning") => "warning",
            Some("info") => "info",
            Some("success") => "notice",
            _ => unreachable!("flash_notices only carry these four types"),
        };
        let (key, text) = match n.get("content") {
            Some(Value::String(t)) => (key, t.clone()),
            Some(Value::Object(o)) if key == "notice" => match o.get("html").and_then(Value::as_str) {
                Some(h) => ("html_notice", h.to_string()),
                None => return Err(Fallback("login notice content")),
            },
            _ => return Err(Fallback("login notice content")),
        };
        flash_now.push((key, text));
    }
    let page = Page {
        title: Some(crate::i18n::t_inferred(&shell.locale, "Canvas Login | Instructure", &[])),
        meta_description: Some(
            "Official Login page for Canvas student login, School Search Canvas, Canvas Network, Canvas Community, and Canvas Free For Teacher accounts.".into(),
        ),
        content,
        no_headers: true,
        body_classes: vec!["full-width", "ic-Login-Body"],
        css_bundles: vec!["login"],
        js_bundles: vec!["login"],
        flash_now,
        // `js_env` runs in the view, after `_head`
        js_env_from_view: true,
        ..Page::default()
    };
    let mut res = page::render(&req, &shell, page).await?;
    let h = res.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    if let Some(c) = outgoing_session_cookie {
        h.append(header::SET_COOKIE, c);
    }
    Ok(res)
}

fn session_val_to_json(v: &SessionVal) -> Option<Value> {
    match v {
        SessionVal::Nil => Some(Value::Null),
        SessionVal::Bool(b) => Some(Value::Bool(*b)),
        SessionVal::Int(n) => Some(json!(n)),
        SessionVal::Str(b, _) => Some(Value::String(String::from_utf8(b.clone()).ok()?)),
        SessionVal::Symbol(s) => Some(Value::String(s.clone())),
        SessionVal::Hash(entries, _) => {
            let mut m = Map::new();
            for (k, val) in entries {
                let ks = match k {
                    SessionVal::Symbol(s) => s.clone(),
                    SessionVal::Str(b, _) => String::from_utf8(b.clone()).ok()?,
                    _ => return None,
                };
                m.insert(ks, session_val_to_json(val)?);
            }
            Some(Value::Object(m))
        }
        _ => None,
    }
}

/// Convert `session["flash"]` into `(ENV.notices, logged_out_flash)`, matching
/// `ApplicationController#flash_notices`. Returns `None` on unsupported keys/types.
fn extract_flash_notices(flash: &SessionVal) -> Option<(Vec<Value>, bool)> {
    let key_str = |v: &SessionVal| match v {
        SessionVal::Symbol(s) => Some(s.clone()),
        SessionVal::Str(b, _) => String::from_utf8(b.clone()).ok(),
        _ => None,
    };
    let discard: Vec<String> = match hash_get(flash, "discard") {
        None | Some(SessionVal::Nil) => Vec::new(),
        Some(SessionVal::Array(items)) => items.iter().map(key_str).collect::<Option<_>>()?,
        Some(_) => return None,
    };
    let Some(SessionVal::Hash(entries, _)) = hash_get(flash, "flashes") else {
        return Some((Vec::new(), false));
    };
    let mut logged_out = false;
    let mut error = None;
    let mut warning = None;
    let mut info = None;
    let mut html_notice = None;
    let mut notice = None;
    for (k, v) in entries {
        let ks = key_str(k)?;
        if discard.contains(&ks) || matches!(v, SessionVal::Nil | SessionVal::Bool(false)) {
            continue;
        }
        match ks.as_str() {
            "logged_out" => logged_out = true,
            "error" => error = Some(session_val_to_json(v)?),
            "warning" => warning = Some(session_val_to_json(v)?),
            "info" => info = Some(session_val_to_json(v)?),
            "html_notice" => html_notice = Some(session_val_to_json(v)?),
            "notice" => notice = Some(session_val_to_json(v)?),
            // `flash_notices` reads only these; the render discards the rest
            _ => {}
        }
    }
    let mut notices = Vec::new();
    if let Some(c) = error {
        notices.push(json!({ "type": "error", "content": c, "icon": "warning" }));
    }
    if let Some(c) = warning {
        notices.push(json!({ "type": "warning", "content": c, "icon": "warning" }));
    }
    if let Some(c) = info {
        notices.push(json!({ "type": "info", "content": c, "icon": "info" }));
    }
    if let Some(c) = html_notice {
        notices.push(json!({ "type": "success", "content": { "html": c }, "icon": "check" }));
    } else if let Some(c) = notice {
        notices.push(json!({ "type": "success", "content": c, "icon": "check" }));
    }
    Some((notices, logged_out))
}

fn is_mobile_or_office_ua(headers: &HeaderMap) -> bool {
    let ua = header_str(headers, "user-agent")
        .unwrap_or_default()
        .to_ascii_lowercase();
    [
        "ipod",
        "iphone",
        "ipad",
        "android",
        "ms-office",
        "microsoft office",
        "word",
        "excel",
        "powerpoint",
        "onenote",
    ]
    .iter()
    .any(|m| ua.contains(m))
}

/// Fast check before mutating login lockout state on HTML login failure.
pub(crate) async fn can_render_login_error(
    ctx: &Ctx,
    parts: &axum::http::request::Parts,
    root_row: Option<&AuthAccountRow>,
    canvas_ap: &AuthProviderRow,
) -> Result<bool, Fallback> {
    if !ctx.app.test_mode || is_mobile_or_office_ua(&parts.headers) {
        return Ok(false);
    }
    let Some(root_row) = root_row else {
        return Ok(false);
    };
    if root_row
        .default_locale
        .as_deref()
        .is_some_and(|l| !l.is_empty() && l != "en")
    {
        return Ok(false);
    }
    // the page renders in English only: no session locale, and a browser
    // locale (when the root has none) that infers English or nothing
    if ctx.session.as_ref().is_some_and(|s| s.has_locale) {
        return Ok(false);
    }
    if root_row.default_locale.as_deref() != Some("en")
        && let Some(header) = header_str(&parts.headers, "accept-language")
        && crate::page::locale::infer_browser_locale(header).map_or(true, |l| l.is_some_and(|l| l != "en"))
    {
        return Ok(false);
    }
    let pool = ctx.app.db.default_pool();
    if canvas_db::settings::get(pool, "deferred_js_bundles")
        .await?
        .is_some_and(|v| !v.is_empty())
    {
        return Ok(false);
    }
    if db::account_brand_config_md5(pool, root_row.id)
        .await
        .map_err(crate::api::raised::db_err)?
        .is_some()
    {
        return Ok(false);
    }
    let site_admin_id = canvas_db::accounts::special(pool, "site_admin")
        .await
        .map_err(crate::api::raised::db_err)?
        .map(|a| a.id);
    let mut acc_ids = vec![root_row.id];
    if let Some(sa) = site_admin_id {
        acc_ids.push(sa);
    }
    let (new_login_ui, default_recaptcha) = eval_policy(ctx, &[], &acc_ids, |p| {
        let new_ui = p.feature_enabled(AccountId(root_row.id), "login_registration_ui_identity");
        let recaptcha = site_admin_id
            .is_some_and(|sa| p.feature_enabled(AccountId(sa), "default_recaptcha_registration_enable"));
        (new_ui, recaptcha)
    })
    .await?;
    let captcha_enabled = serde_json::from_str::<Value>(&canvas_ap.settings)
        .ok()
        .and_then(|v| v.get("enable_captcha").and_then(Value::as_bool))
        .unwrap_or(default_recaptcha);
    if captcha_enabled {
        return Ok(false);
    }
    if !new_login_ui && canvas_ap.jit_provisioning && canvas_ap.auth_filter.as_deref() == Some("observer") {
        return Ok(false);
    }
    Ok(true)
}

/// Renders `Login::CanvasController#unsuccessful_login` HTML 400 response with
/// `flash[:error] = { html: message, timeout: 15_000 }` rendered into `ENV.notices`.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn render_login_error(
    ctx: &Ctx,
    parts: &axum::http::request::Parts,
    params: &Params,
    root_row: Option<&AuthAccountRow>,
    canvas_ap: &AuthProviderRow,
    sess: &mut SessionHash,
    cookie_key: &canvas_core::cookie::CookieKey,
    now_ts: i64,
    message: &str,
) -> Outcome {
    let (true, Some(root_row)) = (can_render_login_error(ctx, parts, root_row, canvas_ap).await?, root_row) else {
        return Err(Fallback("HTML login error page"));
    };
    let pool = ctx.app.db.default_pool();
    let root_id = root_row.id;
    let site_admin_id = canvas_db::accounts::special(pool, "site_admin")
        .await
        .map_err(crate::api::raised::db_err)?
        .map(|a| a.id);
    let mut acc_ids = vec![root_id];
    if let Some(sa) = site_admin_id {
        acc_ids.push(sa);
    }
    let (new_login_ui, confetti_branding, discovery_allowed) = eval_policy(ctx, &[], &acc_ids, |p| {
        let root = AccountId(root_id);
        let new_ui = p.feature_enabled(root, "login_registration_ui_identity");
        let confetti = site_admin_id.is_some_and(|sa| p.feature_enabled(AccountId(sa), "confetti_branding"));
        let disc = p.feature_enabled(root, "native_discovery_page");
        (new_ui, confetti, disc)
    })
    .await?;

    let all_aps = db::list_active_auth_providers(pool, root_id)
        .await
        .map_err(crate::api::raised::db_err)?;
    let aacs_with_buttons: Vec<&AuthProviderRow> = all_aps
        .iter()
        .filter(|ap| ap.auth_type.as_deref().is_some_and(|t| auth_type_svg(t).is_some()))
        .collect();

    let a = assets::get().map_err(Fallback)?;
    let shard = canvas_db::default_shard_id(pool)
        .await
        .map_err(crate::api::raised::db_err)?;
    let (masked_csrf, csrf_set_cookie) = ensure_csrf_token(&parts.headers);
    let host = header_str(&parts.headers, "host").unwrap_or("localhost");
    let scheme = header_str(&parts.headers, "x-forwarded-proto").unwrap_or("http");
    let base_url = format!("{scheme}://{host}");
    let default_host = header_str(&parts.headers, "x-canvas-test-host")
        .filter(|s| !s.is_empty())
        .unwrap_or(host);
    let allow_robot_indexing =
        account_setting_bool(root_row.settings.as_deref(), "enable_search_indexing", false)
            && !account_setting_bool(root_row.settings.as_deref(), "disable_login_search_indexing", false);
    let login_handle_name = account_setting_str(root_row.settings.as_deref(), "login_handle_name")
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Email".to_string());
    let enable_course_catalog =
        account_setting_bool(root_row.settings.as_deref(), "enable_course_catalog", false);
    let self_reg_type: Option<&str> = if canvas_ap.jit_provisioning {
        match canvas_ap.auth_filter.as_deref() {
            Some("all") => Some("all"),
            Some("observer") => Some("observer"),
            _ => None,
        }
    } else {
        None
    };

    let notices = vec![json!({
        "type": "error",
        "content": { "html": message, "timeout": 15000 },
        "icon": "warning",
    })];

    let html = if new_login_ui {
        render_new_login_html(
            pool,
            a,
            shard,
            root_row,
            &aacs_with_buttons,
            params,
            &base_url,
            default_host,
            allow_robot_indexing,
            &login_handle_name,
            enable_course_catalog,
            false,
            self_reg_type,
            confetti_branding,
            discovery_allowed,
            &notices,
            None,
            false,
        )
        .await?
    } else {
        render_classic_login_html(
            pool,
            a,
            shard,
            root_row,
            &aacs_with_buttons,
            params,
            &base_url,
            default_host,
            allow_robot_indexing,
            &login_handle_name,
            enable_course_catalog,
            false,
            self_reg_type,
            false,
            false,
            ctx.csrf.protect.then_some(masked_csrf.as_str()),
            confetti_branding,
            &notices,
        )
        .await?
    };

    let mut res = (StatusCode::BAD_REQUEST, html).into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache, no-store, max-age=0, must-revalidate"));
    h.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("SAMEORIGIN"));
    if let Some(c) = csrf_set_cookie {
        h.append(header::SET_COOKIE, c);
    }
    h.append(header::SET_COOKIE, sess.to_set_cookie(cookie_key, now_ts));
    Ok(res)
}

#[allow(clippy::too_many_arguments)]
fn build_anon_env(
    a: &assets::Assets,
    shard: i64,
    root: &AuthAccountRow,
    base_url: &str,
    default_host: &str,
    confetti_branding: bool,
    new_login_ui: bool,
    notices: &[Value],
) -> Result<Value, Fallback> {
    let variant = "new_styles_normal_contrast";
    let hc_variant = "new_styles_high_contrast";
    let fonts = a.css_url("fonts", variant).map_err(Fallback)?;
    let tinymce_css = a
        .css_url("what_gets_loaded_inside_the_tinymce_editor", variant)
        .map_err(Fallback)?;
    let tinymce_hc_css = a
        .css_url("what_gets_loaded_inside_the_tinymce_editor", hc_variant)
        .map_err(Fallback)?;
    let translation = a
        .url_for("javascripts/translations/en.json")
        .ok_or(Fallback("no translation file"))?;

    let mut features = Map::new();
    features.insert("login_registration_ui_identity".into(), json!(new_login_ui));
    features.insert("new_math_equation_handling".into(), json!(true));

    let mut env = Map::new();
    env.insert("ASSET_HOST".into(), Value::Null);
    env.insert(
        "active_brand_config_json_url".into(),
        json!(a.default_brand_url("json", false)),
    );
    env.insert("active_brand_config".into(), Value::Null);
    env.insert("confetti_branding_enabled".into(), json!(confetti_branding));
    env.insert(
        "url_to_what_gets_loaded_inside_the_tinymce_editor_css".into(),
        json!([a.default_brand_url("css", false), tinymce_css, fonts]),
    );
    env.insert(
        "url_for_high_contrast_tinymce_editor_css".into(),
        json!([a.default_brand_url("css", true), tinymce_hc_css, fonts]),
    );
    env.insert("captcha_site_key".into(), Value::Null);
    env.insert("current_user_id".into(), Value::Null);
    env.insert("current_user_global_id".into(), Value::Null);
    env.insert("current_user_roles".into(), json!(["none"]));
    env.insert("current_user_is_student".into(), json!(false));
    env.insert("current_user_types".into(), json!([]));
    env.insert("current_user_disabled_inbox".into(), json!(false));
    env.insert("files_domain".into(), json!(default_host));
    env.insert("group_information".into(), Value::Null);
    env.insert(
        "DOMAIN_ROOT_ACCOUNT_ID".into(),
        json!((shard * 10_000_000_000_000 + root.id).to_string()),
    );
    env.insert("DOMAIN_ROOT_ACCOUNT_UUID".into(), json!(root.uuid));
    env.insert("k12".into(), json!(false));
    env.insert("help_link_name".into(), json!("Help"));
    env.insert("help_link_icon".into(), json!("help"));
    env.insert("use_high_contrast".into(), json!(false));
    env.insert("DEEP_LINKING_POST_MESSAGE_ORIGIN".into(), json!(base_url));
    env.insert(
        "SETTINGS".into(),
        json!({
            "open_registration": false,
            "collapse_global_nav": false,
            "release_notes_badge_disabled": false,
            "can_add_pronouns": account_setting_bool(root.settings.as_deref(), "can_add_pronouns", false),
            "show_sections_in_course_tray": account_setting_bool(root.settings.as_deref(), "show_sections_in_course_tray", true),
            "enable_content_a11y_checker": false,
            "suppress_assignments": account_setting_bool(root.settings.as_deref(), "suppress_assignments", false),
        }),
    );
    env.insert("RAILS_ENVIRONMENT".into(), json!("test"));
    env.insert("DIRECT_SHARE_ENABLED".into(), json!(false));
    env.insert("CAN_VIEW_CONTENT_SHARES".into(), json!(false));
    env.insert("FEATURES".into(), Value::Object(features));
    env.insert("PRE_COOKIE_CONSENT".into(), json!("null"));
    env.insert("EXPECTED_USAGE_METRICS_BEHAVIOR".into(), json!("no_track_usage"));
    env.insert("current_user".into(), Value::Null);
    env.insert("context_asset_string".into(), Value::Null);
    env.insert("TIMEZONE".into(), json!("Etc/UTC"));
    env.insert("CONTEXT_TIMEZONE".into(), Value::Null);
    env.insert("LOCALES".into(), json!(["en"]));
    env.insert("BIGEASY_LOCALE".into(), json!("en_US"));
    env.insert("FULLCALENDAR_LOCALE".into(), json!("en"));
    env.insert("MOMENT_LOCALE".into(), json!("en"));
    env.insert("rce_auto_save_max_age_ms".into(), json!(86_400_000));
    env.insert("K5_USER".into(), json!(false));
    env.insert("USE_CLASSIC_FONT".into(), json!(false));
    env.insert("LOCALE_TRANSLATION_FILE".into(), json!(translation));
    env.insert("ACCOUNT_ID".into(), json!(root.id.to_string()));
    env.insert("notices".into(), Value::Array(notices.to_vec()));
    env.insert("active_context_tab".into(), Value::Null);
    Ok(Value::Object(env))
}

#[allow(clippy::too_many_arguments)]
fn render_head_html(
    a: &assets::Assets,
    title: &str,
    login_metadata: Option<&str>,
    allow_robot_indexing: bool,
    css_bundles: &[&str],
    js_bundles: &[&str],
    env_val: &Value,
) -> Result<String, Fallback> {
    let variant = "new_styles_normal_contrast";
    let fonts_css = a.css_url("fonts", variant).map_err(Fallback)?;
    let brand_css = a.default_brand_url("css", false);
    let common_css = a.css_url("common", variant).map_err(Fallback)?;
    let mut extra_css = Vec::new();
    for b in css_bundles {
        extra_css.push(a.css_url(b, variant).map_err(Fallback)?);
    }
    if !extra_css.is_empty()
        && std::env::var("DISABLE_CSS_TRANSITIONS").as_deref().unwrap_or("1") == "1"
    {
        extra_css.push(a.css_url("disable_transitions", variant).map_err(Fallback)?);
    }
    let fonts = ["Regular", "Bold", "Italic"]
        .iter()
        .map(|w| {
            a.url_for(&format!("fonts/lato/extended/Lato-{w}.woff2"))
                .ok_or(Fallback("font"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let zone = a
        .url_for("timezone/Etc/UTC.js")
        .ok_or(Fallback("timezone js"))?;
    let locale_js = a
        .url_for("timezone/en_US.js")
        .ok_or(Fallback("locale js"))?;
    let head_scripts = [a.default_brand_url("js", false), zone, locale_js];
    let entries = a.entries();
    let preloads: Vec<String> = js_bundles
        .iter()
        .flat_map(|b| a.scripts_for(b))
        .filter(|p| !entries.contains(p))
        .collect();

    let inst_json = json!({
        "environment": "test",
        "logPageViews": false,
        "editorButtons": [],
        "kalturaSettings": {},
    });
    let env_json = serde_json::to_string(env_val).unwrap_or_else(|_| "{}".into());

    let mut out = String::with_capacity(4096);
    out.push_str("<!DOCTYPE html>\n<html dir=\"ltr\" lang=\"en\">\n<head>\n");
    out.push_str("  <meta charset=\"utf-8\">\n");
    out.push_str("  <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n");
    out.push_str("  <meta name=\"theme-color\" content=\"#334451\">\n");
    if let Some(meta) = login_metadata {
        out.push_str(&format!(
            "  <meta name=\"description\" content=\"{}\">\n",
            html_escape(meta)
        ));
    }
    if !allow_robot_indexing {
        out.push_str("  <meta name=\"robots\" content=\"noindex,nofollow\" />\n");
    }
    out.push_str(&format!("  <title>{}</title>\n", html_escape(title)));
    for f in &fonts {
        out.push_str(&format!(
            "  <link rel=\"preload\" href=\"{f}\" as=\"font\" type=\"font/woff2\" crossorigin=\"anonymous\">\n"
        ));
    }
    out.push_str(&format!(
        "  <link rel=\"stylesheet\" href=\"{fonts_css}\" media=\"screen\" />\n"
    ));
    out.push_str(&format!(
        "  <link rel=\"stylesheet\" href=\"{brand_css}\" media=\"all\" />\n"
    ));
    out.push_str("  <script type=\"text/javascript\">\n    window.CANVAS_COOKIE_CONSENT_STATE = null;\n  </script>\n");
    out.push_str(&format!(
        "  <link rel=\"stylesheet\" href=\"{common_css}\" media=\"all\" />\n"
    ));
    for c in &extra_css {
        out.push_str(&format!(
            "  <link rel=\"stylesheet\" href=\"{c}\" media=\"screen\" />\n"
        ));
    }
    out.push_str("  <script>if (navigator.userAgent.match(/(MSIE|Trident\\/)/)) location.replace('/ie-is-not-supported.html')</script>\n");
    out.push_str("  <script>\n");
    out.push_str(&format!("    INST = {};\n", inst_json));
    out.push_str(&format!("    ENV = {};\n", env_json));
    out.push_str(&format!(
        "    BRANDABLE_CSS_HANDLEBARS_INDEX = {}\n",
        a.handlebars_index
    ));
    out.push_str("      REMOTES = {};\n  </script>\n");
    for s in &head_scripts {
        out.push_str(&format!("  <script src=\"{s}\" defer=\"defer\"></script>"));
    }
    out.push('\n');
    for s in &entries {
        out.push_str(&format!(
            "  <script src=\"{s}\" crossorigin=\"anonymous\" defer=\"defer\"></script>"
        ));
    }
    out.push('\n');
    for p in &preloads {
        out.push_str(&format!(
            "<link rel=\"preload\" href=\"{p}\" as=\"script\" type=\"text/javascript\">\n"
        ));
    }
    if !js_bundles.is_empty() {
        out.push_str("<script>\n//<![CDATA[\n");
        for b in js_bundles {
            out.push_str(&format!("(window.bundles || (window.bundles = [])).push('{b}');\n"));
        }
        out.push_str("//]]>\n</script>\n");
    }
    out.push_str("</head>\n");
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
async fn render_new_login_html(
    pool: &canvas_db::PgPool,
    a: &assets::Assets,
    shard: i64,
    root: &AuthAccountRow,
    aacs_with_buttons: &[&AuthProviderRow],
    params: &Params,
    base_url: &str,
    default_host: &str,
    allow_robot_indexing: bool,
    login_handle_name: &str,
    enable_course_catalog: bool,
    previewing: bool,
    self_reg_type: Option<&str>,
    confetti_branding: bool,
    discovery_allowed: bool,
    notices: &[Value],
    brand: Option<&crate::page::brand::ActiveBrand>,
    custom_labels: bool,
) -> Result<String, Fallback> {
    let _ = (a, shard, base_url, default_host, allow_robot_indexing, confetti_branding, notices);
    // `TermsOfService.ensure_terms_for_account` creates the row when missing
    let global_req = canvas_db::settings::get(pool, "terms_required").await?.is_none_or(|v| v == "true");
    let acct_req = account_setting_bool(root.settings.as_deref(), "account_terms_required", true);
    let (terms_type, passive) =
        db::ensure_terms_of_service(pool, root.id, !(global_req && acct_req), chrono::Utc::now().naive_utc())
            .await
            .map_err(crate::api::raised::db_err)?;
    let terms_required = !(terms_type == "no_terms" || passive);
    let require_aup = terms_type != "no_terms";

    let tou_url = canvas_db::settings::get(pool, "terms_of_use_url")
        .await?
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/acceptable_use_policy".to_string());
    let pp_url = canvas_db::settings::get(pool, "privacy_policy_url")
        .await?
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "http://www.canvaslms.com/policies/privacy-policy".to_string());
    let require_email = account_setting_bool(
        root.settings.as_deref(),
        "require_email_for_registration",
        false,
    );
    let password_policy = extract_password_policy(root.settings.as_deref());
    let forgot_password_url = if params.get("canvas_login") == Some("1") {
        None
    } else {
        account_setting_str(root.settings.as_deref(), "change_password_url")
            .filter(|s| !s.trim().is_empty())
    };
    let invalid_login_faq_url = account_setting_str(root.settings.as_deref(), "login_help_url")
        .filter(|s| !s.trim().is_empty())
        .or(canvas_db::settings::get(pool, "invalid_login_faq_url")
            .await?
            .filter(|s| !s.trim().is_empty()));
    let fft_url = account_setting_str(root.settings.as_deref(), "fft_registration_url")
        .filter(|s| !s.trim().is_empty());
    let discovery_url = account_setting_str(root.settings.as_deref(), "auth_discovery_url")
        .filter(|s| !s.trim().is_empty());
    let discovery_page_active = discovery_allowed
        && account_setting_bool(root.settings.as_deref(), "discovery_page_active", false);
    let discovery_enabled = discovery_page_active || discovery_url.is_some();

    let help_link_name = account_setting_str(root.settings.as_deref(), "help_link_name")
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Help".to_string());
    let help_link_json = json!({
        "text": help_link_name,
        "trackCategory": "help system",
        "trackLabel": "help button",
    })
    .to_string();

    // `new_login_data_attributes` drops nil values only: `x? && "true"` is "false"
    let flag = |b: bool| if b { "true" } else { "false" }.to_string();
    let mut attrs: Vec<(&str, String)> = Vec::new();
    attrs.push(("data-enable-course-catalog", flag(enable_course_catalog)));
    if !aacs_with_buttons.is_empty() {
        let arr: Vec<Value> = aacs_with_buttons
            .iter()
            .map(|ap| {
                let t = ap.auth_type.as_deref().unwrap_or("");
                json!({
                    "id": ap.id,
                    "auth_type": t,
                    "display_name": auth_type_display_name(t),
                })
            })
            .collect();
        attrs.push((
            "data-auth-providers",
            serde_json::to_string(&arr).unwrap_or_default(),
        ));
    }
    if !login_handle_name.is_empty() {
        attrs.push(("data-login-handle-name", login_handle_name.to_string()));
    }
    // `login_logo_url` / `login_logo_text`: a logo other than the default
    let value = |name: &str| brand.and_then(|b| b.value(name));
    if let Some(logo) = value("ic-brand-Login-logo").filter(|l| *l != "login/canvas-logo.svg") {
        attrs.push(("data-login-logo-url", logo.to_string()));
        if let Some(short) = root.name.as_deref().filter(|n| !n.is_empty()) {
            attrs.push(("data-login-logo-text", short.to_string()));
        }
    }
    // `ic-brand-Login-body-bgd-color` (default from brandable_variables.json)
    attrs.push(("data-body-bg-color", value("ic-brand-Login-body-bgd-color").unwrap_or("#334451").to_string()));
    if let Some(img) = value("ic-brand-Login-body-bgd-image") {
        attrs.push(("data-body-bg-image", img.to_string()));
    }
    if previewing {
        attrs.push(("data-is-preview-mode", "true".into()));
    }
    if let Some(sr) = self_reg_type {
        attrs.push(("data-self-registration-type", sr.to_string()));
    }
    attrs.push(("data-terms-required", flag(terms_required)));
    attrs.push(("data-terms-of-use-url", tou_url));
    attrs.push(("data-privacy-policy-url", pp_url));
    attrs.push(("data-require-email", flag(require_email)));
    if let Value::Object(ref m) = password_policy
        && !m.is_empty()
    {
        attrs.push((
            "data-password-policy",
            serde_json::to_string(&password_policy).unwrap_or_default(),
        ));
    }
    if let Some(u) = forgot_password_url {
        attrs.push(("data-forgot-password-url", u));
    }
    if let Some(u) = invalid_login_faq_url {
        attrs.push(("data-invalid-login-faq-url", u));
    }
    attrs.push(("data-help-link", help_link_json));
    if require_aup {
        attrs.push(("data-require-aup", "true".into()));
    }
    if discovery_enabled {
        attrs.push(("data-discovery-enabled", "true".into()));
    }
    // `custom_message_for`: explicit values only, newlines folded
    if custom_labels {
        for (var, attr) in [
            ("ic-brand-Login-custom-message", "data-custom-message-login"),
            ("ic-brand-Registration-custom-message", "data-custom-message-registration"),
            ("ic-brand-Registration-parent-custom-message", "data-custom-message-registration-parent"),
        ] {
            if let Some(v) = value(var) {
                let folded: String = v.split(['\r', '\n']).filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" ");
                let folded = folded.trim();
                if !folded.is_empty() {
                    attrs.push((attr, folded.to_string()));
                }
            }
        }
    }
    if let Some(u) = fft_url {
        attrs.push(("data-free-for-teacher-registration-url", u));
    }

    // `login/canvas/new_login.html.erb`, rendered in the bare layout
    let mut out = String::from("<div id=\"new_login_data\"");
    for (k, v) in attrs {
        out.push_str(&format!(" {k}=\"{}\"", html_escape(&v)));
    }
    out.push_str("></div>\n\n<div id=\"new_login_safe_to_mount\"></div>\n");
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
/// The classic page with its own head and wrapper, for the HTML login
/// error response, whose `{ html, timeout }` notice the layout can't print.
#[allow(clippy::too_many_arguments)]
async fn render_classic_login_html(
    pool: &canvas_db::PgPool,
    a: &assets::Assets,
    shard: i64,
    root: &AuthAccountRow,
    aacs_with_buttons: &[&AuthProviderRow],
    params: &Params,
    base_url: &str,
    default_host: &str,
    allow_robot_indexing: bool,
    login_handle_name: &str,
    enable_course_catalog: bool,
    previewing: bool,
    self_reg_type: Option<&str>,
    used_remember_me: bool,
    logged_out_flash: bool,
    csrf: Option<&str>,
    confetti_branding: bool,
    notices: &[Value],
) -> Result<String, Fallback> {
    let env_val = build_anon_env(a, shard, root, base_url, default_host, confetti_branding, false, notices)?;
    let mut out = render_head_html(
        a,
        "Canvas Login | Instructure",
        Some(
            "Official Login page for Canvas student login, School Search Canvas, Canvas Network, Canvas Community, and Canvas Free For Teacher accounts.",
        ),
        allow_robot_indexing,
        &["login"],
        &["login"],
        &env_val,
    )?;
    out.push_str("<body class=\"full-width ic-Login-Body no-headers\">\n");
    out.push_str("<div id=\"flash_message_holder\"></div>\n<div id=\"flash_screenreader_holder\"></div>\n");
    out.push_str("<div id=\"application\" class=\"ic-app \">\n");
    out.push_str("  <div id=\"wrapper\" class=\"ic-Layout-wrapper\">\n    <div id=\"main\" class=\"ic-Layout-columns\">\n");
    out.push_str("      <div id=\"not_right_side\" class=\"ic-app-main-content\">\n        <div id=\"content-wrapper\" class=\"ic-Layout-contentWrapper\">\n          <div id=\"content\" class=\"ic-Layout-contentMain\" role=\"main\">\n");
    out.push_str(
        &render_classic_login_content(
            pool,
            root,
            aacs_with_buttons,
            params,
            default_host,
            login_handle_name,
            enable_course_catalog,
            previewing,
            self_reg_type,
            used_remember_me,
            logged_out_flash,
            &a.url_for("images/login/canvas-logo.svg").ok_or(Fallback("login logo asset"))?,
            "Canvas by Instructure",
            csrf,
            "en",
        )
        .await?,
    );
    out.push_str("          </div>\n        </div>\n      </div>\n    </div>\n  </div>\n</div>\n");
    out.push_str("<div id=\"aria_alerts\" class=\"hide-text affix\" role=\"alert\" aria-live=\"assertive\"></div>\n</body>\n</html>\n");
    Ok(out)
}

/// `login/canvas/new.html.erb`: the content the application layout wraps.
#[allow(clippy::too_many_arguments)]
async fn render_classic_login_content(
    pool: &canvas_db::PgPool,
    root: &AuthAccountRow,
    aacs_with_buttons: &[&AuthProviderRow],
    params: &Params,
    default_host: &str,
    login_handle_name: &str,
    enable_course_catalog: bool,
    previewing: bool,
    self_reg_type: Option<&str>,
    used_remember_me: bool,
    logged_out_flash: bool,
    logo_url: &str,
    logo_alt: &str,
    csrf: Option<&str>,
    locale: &str,
) -> Result<String, Fallback> {
    // `login/canvas/_new_login_content` (scope `login.canvas.new_login_content`)
    let t = |key: &str, default: &str| html_escape(&crate::i18n::t(locale, &format!("login.canvas.new_login_content.{key}"), default, &[]));
    let ti = |default: &str| html_escape(&crate::i18n::t_inferred(locale, default, &[]));
    let btn_type = if previewing { "button" } else { "submit" };
    let unique_id = params
        .get("login_hint")
        .or_else(|| {
            if let Some(crate::api::Param::Hash(m)) = params.value("pseudonym_session") {
                m.get("unique_id").and_then(|p| p.text())
            } else {
                None
            }
        })
        .unwrap_or("");
    let forgot_url = if params.get("canvas_login") == Some("1") {
        None
    } else {
        account_setting_str(root.settings.as_deref(), "change_password_url")
            .filter(|s| !s.trim().is_empty())
    };
    let show_opensource = canvas_db::settings::get(pool, "show_opensource_linkback")
        .await?
        .as_deref()
        == Some("true");
    let help_link_name = account_setting_str(root.settings.as_deref(), "help_link_name")
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| crate::i18n::t_inferred(locale, "Help", &[]));
    // `session_timeout_enabled?`: the `sessions` plugin setting
    let session_timeout_enabled = canvas_db::modules_rows::plugin_setting_enabled(pool, "sessions").await?;
    // `support_url`: the root's setting, else `default_support_url`
    let support_url = match account_setting_str(root.settings.as_deref(), "support_url") {
        Some(u) => Some(u),
        None => canvas_db::settings::get(pool, "default_support_url").await?,
    };

    let mut out = String::new();
    let preview_cls = if previewing { " ic-Login--previewing" } else { "" };
    out.push_str(&format!(
        "<div class=\"ic-Login{preview_cls}\">\n  <div class=\"ic-Login__container\">\n    <div class=\"ic-Login__content\">\n      <div class=\"ic-Login__innerContent\">\n"
    ));
    out.push_str("        <div class=\"ic-Login-header\">\n          <div class=\"ic-Login-header__logo\">\n");
    out.push_str(&format!(
        "            <img alt=\"{}\" src=\"{}\" />\n",
        html_escape(logo_alt),
        html_escape(logo_url)
    ));
    out.push_str("          </div>\n          <div class=\"ic-Login-header__links\">\n");
    if self_reg_type == Some("all") {
        out.push_str(&format!(
            "            <a id=\"register_link\" class=\"ic-Login__link ic-Login__register-banner\" href=\"/register_from_website\">\n              <div class=\"ic-Login__banner-title\">{}</div>\n              <div class=\"ic-Login__banner-subtitle\">{}</div>\n            </a>\n",
            ti("Need a Canvas Account?"),
            ti("Click Here, It's Free!")
        ));
    }
    if enable_course_catalog {
        out.push_str(&format!("            <a href=\"/search/all_courses\" class=\"ic-Login__link\">{}</a>\n", t("browse_courses", "Browse courses")));
    }
    out.push_str("          </div>\n        </div>\n");

    let handle_esc = html_escape(login_handle_name);
    let uid_esc = html_escape(unique_id);
    // `form_tag`: the utf8 input, then a token while forgery protection is on
    let token_input = csrf.map_or(String::new(), |t| {
        format!("<input type=\"hidden\" name=\"authenticity_token\" value=\"{}\" autocomplete=\"off\" />", html_escape(t))
    });
    let autofocus = if previewing { "" } else { " autofocus=\"autofocus\"" };
    // `text_field` drops a blank `value`
    let uid_attr = if unique_id.is_empty() { String::new() } else { format!(" value=\"{uid_esc}\"") };

    out.push_str("        <div class=\"ic-Login__body\">\n");
    out.push_str(&format!(
        "          <form id=\"login_form\" action=\"/login/canvas\" accept-charset=\"UTF-8\" method=\"post\"><input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" />{token_input}\n"
    ));
    let log_in = t("log_in", "Log In");
    out.push_str(&format!("            <h1 class=\"ui-helper-hidden-accessible\">\n              {log_in}\n            </h1>\n"));
    out.push_str("            <input type=\"hidden\" name=\"redirect_to_ssl\" value=\"1\"/>\n");
    out.push_str(&format!(
        "            <div class=\"ic-Form-control ic-Form-control--login\">\n              <label class=\"ic-Label\" for=\"pseudonym_session_unique_id\">{handle_esc}</label>\n              <input class=\"ic-Input text\"{uid_attr}{autofocus} type=\"text\" name=\"pseudonym_session[unique_id]\" id=\"pseudonym_session_unique_id\" />\n            </div>\n"
    ));
    out.push_str(&format!(
        "            <div class=\"ic-Form-control ic-Form-control--login\">\n              <label class=\"ic-Label\" for=\"pseudonym_session_password\">{}</label>\n              <input class=\"ic-Input text\" role=\"textbox\" type=\"password\" name=\"pseudonym_session[password]\" id=\"pseudonym_session_password\" />\n            </div>\n",
        t("labels.password", "Password")
    ));
    out.push_str("            <div class=\"ic-Login__actions\">\n              <div class=\"ic-Login__actions-timeout\">\n");
    if !session_timeout_enabled {
        let checked = if used_remember_me { " checked=\"checked\"" } else { "" };
        out.push_str(&format!(
            "                <input name=\"pseudonym_session[remember_me]\" type=\"hidden\" value=\"0\" autocomplete=\"off\" /><input type=\"checkbox\" value=\"1\"{checked} name=\"pseudonym_session[remember_me]\" id=\"pseudonym_session_remember_me\" />\n                <label for=\"pseudonym_session_remember_me\">{}</label>\n",
            t("labels.remember_me", "Stay signed in")
        ));
    }
    let (fp_href, fp_cls) = match forgot_url {
        Some(ref u) => (html_escape(u), "ic-Login__link not_external"),
        None => ("#".to_string(), "ic-Login__link forgot_password_link"),
    };
    out.push_str(&format!(
        "                <div class=\"ic-Login__forgot\">\n                  <a class=\"{fp_cls}\" id=\"login_forgot_password\" href=\"{fp_href}\">{}</a>\n                </div>\n              </div>\n",
        html_escape(&crate::i18n::t(locale, "login.canvas.forgot_password_link.dont_know_password", "Forgot Password?", &[]))
    ));
    out.push_str(&format!(
        "              <div class=\"ic-Form-control ic-Form-control--login\">\n                <input type=\"{btn_type}\" name=\"commit\" value=\"{log_in}\" class=\"Button Button--login\" data-disable-with=\"{log_in}\" />\n              </div>\n            </div> <!-- ic-Login__actions -->\n"
    ));

    // SSO buttons (`_sso_buttons.html.erb`)
    if !aacs_with_buttons.is_empty() {
        let only_one = aacs_with_buttons.len() < 2;
        out.push_str("            <div class=\"ic-Login__sso\">\n              <ul class=\"ic-Login__sso-list\">\n");
        for ap in aacs_with_buttons {
            let t = ap.auth_type.as_deref().unwrap_or("");
            let same_type_count = aacs_with_buttons
                .iter()
                .filter(|other| other.auth_type.as_deref() == Some(t))
                .count();
            let href = if same_type_count < 2 {
                format!("/login/{t}")
            } else {
                format!("/login/{t}/{}", ap.id)
            };
            let has_text_cls = if only_one {
                "ic-Login__sso-button--has-text "
            } else {
                ""
            };
            let msg = html_escape(&crate::i18n::t_inferred(locale, "Login with %{provider}", &[("provider", auth_type_display_name(t))]));
            let svg = auth_type_svg(t).unwrap_or("");
            out.push_str(&format!(
                "                <li class=\"ic-Login__sso-list__item\">\n                  <a href=\"{href}\" class=\"Button Button--primary {has_text_cls}ic-Login__sso-button ic-Login__sso-button--{t}\">\n                    <span class=\"ic-Login_icon-sso ic-Login_icon-sso--icon-only\" role=\"presentation\">\n  {svg}\n</span>\n"
            ));
            if only_one {
                out.push_str(&format!(
                    "                    <span class=\"ic-Login__sso-button__title ic-Login__sso-button__title--{t}\">\n    {msg}\n  </span>\n"
                ));
            } else {
                out.push_str(&format!(
                    // the partial's closing tag is `<span>` (sic)
                    "                    <span class=\"screenreader-only\">{msg}<span>\n"
                ));
            }
            out.push_str("                  </a>\n                </li>\n");
        }
        out.push_str("              </ul>\n            </div>\n");
    }

    out.push_str("          </form>\n");
    out.push_str(&format!(
        "          <form id=\"forgot_password_form\" style=\"display: none;\" action=\"/forgot_password\" accept-charset=\"UTF-8\" method=\"post\"><input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" />{token_input}\n"
    ));
    out.push_str(&format!("            <h1 class=\"ui-helper-hidden-accessible\">{}</h1>\n", ti("Forgot Password?")));
    out.push_str(&format!(
        "            <p id=\"forgot_password_instructions\" class=\"ic-Login__forgot-text\">\n              {}\n            </p>\n",
        html_escape(&crate::i18n::t(
            locale,
            "login.canvas.new_login_content.login_handle",
            "Enter your %{login_handle_name} and we'll send you a link to change your password.",
            &[("login_handle_name", login_handle_name)]
        ))
    ));
    out.push_str(&format!(
        "            <div class=\"ic-Form-control ic-Form-control--login\">\n              <label for=\"pseudonym_session_unique_id_forgot\" class=\"ic-Label\">\n                {handle_esc}\n              </label>\n              <input aria-describedby=\"forgot_password_instructions\" class=\"ic-Input email_address text\" type=\"text\" name=\"pseudonym_session[unique_id_forgot]\" value=\"\" id=\"pseudonym_session_unique_id_forgot\" />\n            </div>\n"
    ));
    out.push_str(&format!(
        "            <div class=\"ic-Form-control ic-Form-control--login\">\n              <div class=\"ic-Login__actions\">\n                <a class=\"ic-Login__actions--left ic-Login__link login_link\" href=\"/login\">{back}</a>\n                <button type=\"{btn_type}\" class=\"Button Button--login\">\n                  {request}\n                </button>\n              </div> <!-- end ic-Login__actions -->\n            </div>\n          </form>\n",
        back = t("back_to_login", "Back to Login"),
        request = t("buttons.request_password", "Request Password"),
    ));
    out.push_str("        </div> <!-- end ic-Login__body -->\n      </div> <!-- end ic-Login__innerContent  -->\n      <footer role=\"contentinfo\" id=\"footer\" class=\"ic-Login-footer\">\n        <div id=\"footer-links\" class=\"ic-Login-footer__links\">\n");
    if show_opensource {
        out.push_str(&format!(
            "          <a href=\"http://instructure.com\">{}</a>\n",
            t("open_source_learning_management_system", "Open Source LMS")
        ));
    }
    out.push_str(&format!(
        "          <a class=\"{}help_dialog_trigger\" data-track-category=\"help system\" data-track-label=\"help button\" href=\"{}\">{}</a>\n",
        if support_url.is_some() { "support_url " } else { "" },
        html_escape(support_url.as_deref().unwrap_or("#")),
        html_escape(&help_link_name)
    ));
    out.push_str("        </div>\n        <a href=\"http://www.instructure.com\" class=\"ic-Login-footer__logo-link\" aria-label=\"By Instructure\">\n");
    out.push_str(INSTRUCTURE_LOGO_SVG);
    out.push_str("\n        </a>\n        <div id=\"footer-epilogue\" class=\"ic-Login-footer__links\">\n          \n        </div>\n      </footer>\n    </div> <!-- end ic-Login__content -->\n  </div>\n</div> <!-- end ic-Login -->\n");
    if logged_out_flash && !default_host.is_empty() {
        out.push_str(&format!(
            "<img class=\"hidden-readable\" src=\"//{}/file_session/clear\"/>\n",
            html_escape(default_host)
        ));
    }
    Ok(out)
}

// ============================================================================
// GET /login/oauth2/confirm (`OAuth2ProviderController#confirm`)
// ============================================================================

async fn oauth2_confirm_page(
    mut req: Req,
    cookie_hdr: Option<HeaderValue>,
) -> Result<Response, Fallback> {
    // `before_action :require_user`
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let l = shell.locale.as_str();
    let cookie_key = &req.ctx.app.cookie_key;
    let mut hdrs = HeaderMap::new();
    if let Some(c) = cookie_hdr {
        hdrs.insert(header::COOKIE, c);
    }
    let now_ts = req.ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers_with_expiry(
        cookie_key,
        &hdrs,
        now_ts,
        req.ctx.session_expire_after,
    );

    let Some(oauth2_val) = sess.get("oauth2").cloned() else {
        // Rails sets `flash[:error] = "Must submit new OAuth2 request"` and redirects to login_url
        return Err(Fallback("oauth2 confirm missing session[:oauth2]"));
    };

    let client_id_raw = hash_get_str(&oauth2_val, "client_id").unwrap_or_default();
    let redirect_uri = hash_get_str(&oauth2_val, "redirect_uri").unwrap_or_default();
    let scopes = hash_get_vec_str(&oauth2_val, "scopes");

    let pool = req.ctx.app.db.default_pool();
    let Some(key_id) = parse_local_id(&client_id_raw)? else {
        return Err(Fallback("oauth2 confirm invalid client_id"));
    };
    let Some(key) = db::find_developer_key(pool, key_id)
        .await
        .map_err(crate::api::raised::db_err)?
        .filter(|k| k.workflow_state == "active")
    else {
        return Err(Fallback("oauth2 confirm missing developer key"));
    };

    // SECURITY: `provider.can_issue_token?(@current_user, logged_in_user)`
    let current_user_id = shell.user.id;
    let logged_in_user_id = req
        .ctx
        .login
        .as_ref()
        .and_then(|l| l.real.as_ref().map(|r| r.user.id))
        .unwrap_or(current_user_id);
    let can_issue = if key.trusted.unwrap_or(false) {
        true
    } else {
        tokens::token_grants_create_or_update(&req.ctx, current_user_id, logged_in_user_id).await?
    };
    if !can_issue {
        let mut q = vec![
            ("error", "client_not_allowed_for_user".to_string()),
            (
                "error_description",
                "The current user is logged in but does not have permission to authorize this application."
                    .to_string(),
            ),
        ];
        if let Some(st) = req.params.get("state") {
            q.push(("state", st.to_string()));
        }
        let target = oauth2::build_final_redirect(&mut sess, &req.base_url(), &redirect_uri, &q);
        let mut res = redirect::found(&target);
        res.headers_mut()
            .append(header::SET_COOKIE, sess.to_set_cookie(cookie_key, now_ts));
        // `redirect_to` keeps the flash, which `sess` still holds
        res.extensions_mut().insert(page::FlashSwept);
        return Ok(res);
    }

    // `special_confirm_message`: the Commons key's data residency notice
    let special_message = match canvas_db::settings::get(pool, "commons_developer_key_id").await? {
        Some(commons_id) if !commons_id.is_empty() && commons_id == shell.global_id(key.id).to_string() => {
            if l != "en" {
                return Err(Fallback("oauth2 confirm commons residency in locale"));
            }
            Some(commons_residency_message(&redirect_uri))
        }
        _ => None,
    };

    // Generate `custom_csrf_token = SecureRandom.hex(24)` (48 hex chars) and persist in session[:oauth2]
    let custom_csrf_token = random_hex(24);
    let updated_oauth2 = match oauth2_val {
        SessionVal::Hash(mut entries, default) => {
            entries.retain(|(k, _)| {
                !matches!(k, SessionVal::Symbol(s) if s == "custom_csrf_token")
                    && !matches!(k, SessionVal::Str(b, _) if b == b"custom_csrf_token")
            });
            entries.push((
                SessionVal::Symbol("custom_csrf_token".into()),
                SessionVal::str_utf8(&custom_csrf_token),
            ));
            SessionVal::Hash(entries, default)
        }
        other => other,
    };
    sess.set("oauth2", updated_oauth2);

    let (masked_csrf, csrf_set_cookie) = ensure_csrf_token(&hdrs);
    let mut flag_acc_ids = vec![shell.root.id];
    if shell.site_admin != shell.root.id {
        flag_acc_ids.push(shell.site_admin);
    }
    let deny_post = eval_policy(&req.ctx, &[], &flag_acc_ids, |p| {
        p.feature_enabled(AccountId(shell.root.id), "oauth2_deny_post")
    })
    .await?;
    let app_name_raw = key.app_name();
    let app_name = html_escape(&app_name_raw);
    let short_name = html_escape(shell.user.short_name());
    let profile_url = format!("{}/about/{}", req.base_url(), shell.user.id);
    let logo_src = assets::get()
        .ok()
        .and_then(|a| a.url_for("images/login/canvas-logo@2x.png"))
        .unwrap_or_else(|| "/images/login/canvas-logo@2x.png".to_string());

    let logo_alt = html_escape(&crate::i18n::t_inferred(l, "Canvas by Instructure", &[]));
    let icon_alt = html_escape(&crate::i18n::t_inferred(l, "Provider icon", &[]));
    let allow_app = crate::i18n::mt(
        l,
        "oauth2_provider.confirm_form.details.allow_application",
        "%{app_name} is requesting access to your account.",
        &[("app_name", &app_name_raw)],
    );
    let user_link = format!(
        "<a popup=\"true\" target=\"_blank\" href=\"{}\">{short_name}</a>",
        html_escape(&profile_url)
    );
    let login_name = crate::i18n::mt(
        l,
        "oauth2_provider.confirm_form.details.login_name",
        "You are authorizing this app as %{user_name}.",
        &[("user_name", "\x01")],
    )
    .replace('\x01', &user_link);
    let cancel_lbl = html_escape(&crate::i18n::t(l, "oauth2_provider.confirm_form.cancel", "Cancel", &[]));
    let auth_lbl = html_escape(&crate::i18n::t_inferred(l, "Authorize", &[]));
    let wait_lbl = html_escape(&crate::i18n::t_inferred(l, "Please wait...", &[]));
    let remember_lbl = html_escape(&crate::i18n::t(
        l,
        "oauth2_provider.confirm_form.labels.remember_access",
        "Remember my authorization for this service",
        &[],
    ));

    let mut content = String::with_capacity(2048);
    content.push_str("<div id=\"modal-box\" class=\"ic-Login-confirmation\">\n");
    content.push_str("  <header class=\"ic-Login-confirmation__header\">\n");
    content.push_str(&format!(
        "    <img class=\"ic-Login-confirmation__logo\" alt=\"{logo_alt}\" src=\"{}\" />\n",
        html_escape(&logo_src)
    ));
    content.push_str("  </header>\n  <div class=\"ic-Login-confirmation__content\">\n");
    content.push_str("    <h2 class=\"ic-Login-confirmation__headline\">\n");
    if let Some(ref icon_url) = key.icon_url
        && !icon_url.is_empty()
    {
        content.push_str(&format!(
            "      <img alt=\"{icon_alt}\" class=\"ic-Login-confirmation__auth-icon\" src=\"{}\" />\n",
            html_escape(icon_url)
        ));
    }
    content.push_str(&format!("      {app_name}\n    </h2>\n"));
    content.push_str(&format!(
        "    <p><strong>{allow_app}</strong></p>\n"
    ));
    content.push_str(&format!(
        "    <p>\n      {login_name}\n",
    ));
    if let Some(ref email) = shell.email
        && !email.is_empty()
        && email != shell.user.short_name()
    {
        let email_msg = html_escape(&crate::i18n::t(
            l,
            "oauth2_provider.confirm_form.details.email",
            "Your email address is %{email}.",
            &[("email", email)],
        ));
        content.push_str(&format!(
            "      <br/>\n      {email_msg}\n",
        ));
    }
    content.push_str("    </p>\n");
    if let Some(msg) = &special_message {
        content.push_str(&format!("    <p>{msg}</p>\n"));
    }

    // `form_tag`: the utf8 enforcer, then a token while forgery protection is on
    let token_tags = if req.ctx.csrf.protect {
        format!(
            "<input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" /><input type=\"hidden\" name=\"authenticity_token\" value=\"{}\" autocomplete=\"off\" />",
            html_escape(&masked_csrf)
        )
    } else {
        "<input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" />".to_string()
    };
    if deny_post {
        content.push_str(&format!(
            "    <form id=\"oauth2_deny_form\" style=\"display:none\" action=\"/login/oauth2/deny\" accept-charset=\"UTF-8\" method=\"post\">{token_tags}</form>\n"
        ));
    }
    content.push_str(&format!(
        "    <form id=\"oauth2_accept_form\" action=\"/login/oauth2/accept\" accept-charset=\"UTF-8\" method=\"post\">{token_tags}\n"
    ));
    content.push_str(&format!(
        "      <input type=\"hidden\" name=\"custom_csrf_token\" id=\"custom_csrf_token\" value=\"{}\" autocomplete=\"off\" />\n",
        html_escape(&custom_csrf_token)
    ));
    content.push_str("      <div class=\"button_box ic-Login-confirmation__actions\">\n");
    if deny_post {
        content.push_str(&format!(
            "        <button type=\"submit\" form=\"oauth2_deny_form\" class=\"Button Button--block\">{cancel_lbl}</button>\n"
        ));
    } else {
        content.push_str(&format!(
            "        <a class=\"Button Button--block\" href=\"/login/oauth2/deny\">{cancel_lbl}</a>\n"
        ));
    }
    content.push_str(&format!(
        "        <input type=\"submit\" name=\"commit\" value=\"{auth_lbl}\" class=\"Button Button--primary Button--block\" data-disable-with=\"{wait_lbl}\" />\n      </div>\n"
    ));
    if scopes.len() == 1 && scopes[0] == "/auth/userinfo" {
        content.push_str(&format!(
            "      <div class=\"control-group\">\n        <input type=\"checkbox\" name=\"remember_access\" id=\"remember_access\" value=\"1\" class=\"checkbox\" />\n        <label class=\"checkbox\" for=\"remember_access\">{remember_lbl}</label>\n      </div>\n"
        ));
    }
    content.push_str("    </form>\n  </div>\n</div>\n");

    let page = Page {
        title: Some(crate::i18n::t(l, "oauth2_provider.confirm.page_title", "App Login", &[])),
        css_bundles: vec!["login_confirm"],
        js_bundles: vec!["oauth2_confirm"],
        no_headers: true,
        body_classes: vec!["full-width", "modal", "body--login-confirmation"],
        content,
        // `oauth2_provider#confirm` never calls `js_env`
        js_env_from_view: true,
        ..Page::default()
    };
    let mut res = page::render(&req, &shell, page).await?;
    // the page rendered the incoming flash, which its session write sweeps
    sess.delete("flash");
    res.headers_mut()
        .append(header::SET_COOKIE, sess.to_set_cookie(cookie_key, now_ts));
    if let Some(c) = csrf_set_cookie {
        res.headers_mut().append(header::SET_COOKIE, c);
    }
    res.extensions_mut().insert(page::FlashSwept);
    Ok(res)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::routes::auth::session_cookie::marshal_hash;

    #[test]
    fn extract_flash_notices_matches_rails_order_and_discard() {
        let flash = marshal_hash(vec![
            ("discard", SessionVal::Array(vec![SessionVal::str_utf8("warning")])),
            (
                "flashes",
                marshal_hash(vec![
                    ("notice", SessionVal::str_utf8("Signed in")),
                    ("warning", SessionVal::str_utf8("Ignored")),
                    (
                        "error",
                        marshal_hash(vec![
                            ("html", SessionVal::str_utf8("Bad login")),
                            ("timeout", SessionVal::Int(15_000)),
                        ]),
                    ),
                    ("logged_out", SessionVal::Bool(true)),
                ]),
            ),
        ]);
        let (notices, logged_out) = extract_flash_notices(&flash).expect("supported");
        assert!(logged_out);
        assert_eq!(
            notices,
            vec![
                json!({ "type": "error", "content": { "html": "Bad login", "timeout": 15000 }, "icon": "warning" }),
                json!({ "type": "success", "content": "Signed in", "icon": "check" }),
            ]
        );

        let unknown = marshal_hash(vec![(
            "flashes",
            marshal_hash(vec![("custom_key", SessionVal::str_utf8("x"))]),
        )]);
        assert!(extract_flash_notices(&unknown).is_none());
    }
}

/// `OAuth2ProviderController#special_confirm_message` for the Commons key:
/// the region its redirect URI names, else the US (`mt` renders the link).
fn commons_residency_message(redirect_uri: &str) -> String {
    let has = |host: &str| redirect_uri.contains(host);
    let any_env = |site: &str| ["prod", "beta"].iter().any(|e| redirect_uri.contains(&format!("commons-{site}-{e}.instructure.com")));
    let (region, place) = if has("commons.ca-central.canvaslms.com") || any_env("yul") {
        ("Canada", "Canada")
    } else if has("commons.eu-central.canvaslms.com") || any_env("fra") {
        ("Europe", "Germany")
    } else if has("commons.sydney.canvaslms.com") || any_env("syd") {
        ("Australia", "Australia")
    } else if has("commons.singapore.canvaslms.com") || any_env("sin") {
        ("Asia Pacific", "Singapore")
    } else {
        ("the US", "the United States")
    };
    format!(
        "Instructure hosts Canvas Commons in the region chosen by your institution, which is {region}. This means that when you use Canvas Commons your personal data will be stored and processed in {place}. These personal data elements include: name, email address, Canvas User ID, Canvas login name, Canvas Avatar, IP Address, Canvas Commons resources favorited by you, and comments you make to any resources in Canvas Commons. You can find more information about Instructure\u{2019}s privacy practices <a href=\"https://www.instructure.com/policies/privacy\">here</a>."
    )
}
