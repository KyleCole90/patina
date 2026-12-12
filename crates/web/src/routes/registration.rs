//! Public one-off routes nothing else owns: `public/simple_response.json`,
//! `graphql#graphiql`, `announcements#public_feed` (Atom), `plugins#show`
//! for canvadocs, `media_objects#create_media_object`, and
//! `communication_channels#confirm` (`/register/:nonce`) for a logged-out
//! creation_pending user.

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::Response;
use axum::routing::get;
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::registration_rows as db;
use serde_json::{Map, Value, json};

use super::accounts::settings_data::TIME_ZONES;
use super::auth::crypto::{canvas_slug, friendly_token, random_hex, scrypt_encrypt};
use super::auth::session_cookie::{SessionHash, SessionVal, fresh_csrf_cookie};
use super::ported;
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};
use crate::page::{self, Page, Req, Shell, assets};
use crate::redirect::html_escape;

mod atom;
mod feeds;
mod password_reset;
mod public_feeds_w16;
pub(super) mod plugins;
mod plugins_registry;
mod public;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/register/{nonce}", ported(get(confirm_get).post(confirm_post)))
        .route("/pseudonyms/{id}/register/{nonce}", ported(get(confirm_pseudonym_get)))
        .route(
            "/pseudonyms/{id}/change_password/{nonce}",
            ported(
                get(super::auth::confirm_change_password)
                    .post(password_reset::change_password),
            ),
        )
        .route("/simple_response.json", ported(get(public::simple_response)))
        .route("/graphiql", ported(get(public::graphiql)))
        .route("/feeds/announcements/{feed_code}", ported(get(feeds::announcements_feed)))
        .route("/feeds/courses/{feed_code}", ported(get(public_feeds_w16::courses_feed)))
        .route("/feeds/enrollments/{feed_code}", ported(get(public_feeds_w16::courses_feed)))
        .route("/feeds/forums/{feed_code}", ported(get(public_feeds_w16::forums_feed)))
        .route("/feeds/topics/{discussion_topic_id}/{feed_code}", ported(get(public_feeds_w16::topic_entries_feed)))
        .route("/feeds/users/{feed_code}", ported(get(public_feeds_w16::users_feed)))
        .route("/feeds/groups/{feed_code}", ported(get(feeds::groups_feed)))
        .route("/feeds/conversations/{feed_code}", ported(get(feeds::conversations_feed)))
        .route(
            "/plugins/{id}",
            ported(get(plugins::show).put(plugins::update).patch(plugins::update)),
        )
}

/// What `confirm` decided before its `register` branch, for the one case
/// ported: a logged-out creation_pending user with an unconfirmed channel,
/// no enrollment or admin role, on the domain root account, and no
/// merge opportunities.
struct Pending {
    cc: db::ConfirmChannel,
    user: canvas_db::auth_rows::AuthUserRow,
    root: canvas_db::auth_rows::AuthAccountRow,
    /// `@pseudonym.unique_id`: the channel path, or "" when it's taken.
    unique_id: String,
    terms_required: bool,
}

async fn load_pending(
    ctx: &crate::Ctx,
    nonce: &str,
    params: &api::Params,
    logged_in: bool,
) -> Result<Pending, Fallback> {
    let pool = ctx.app.db.default_pool();
    let Some(cc) = db::channel_by_code(pool, nonce).await? else {
        return Err(Fallback("confirm no channel"));
    };
    if cc.path_type != "email" || !plain_email(&cc.path) {
        return Err(Fallback("confirm channel type or address"));
    }
    if logged_in {
        return Err(Fallback("confirm while logged in"));
    }
    if params.has("enrollment") || params.has("confirm") || params.has("transfer_enrollment") {
        return Err(Fallback("confirm enrollment or merge params"));
    }
    let user = canvas_db::auth_rows::find_user(pool, cc.user_id).await?.ok_or(Fallback::NOT_FOUND)?;
    if user.workflow_state != "creation_pending" || cc.workflow_state != "unconfirmed" {
        return Err(Fallback("confirm user or channel state"));
    }
    if db::user_has_enrollments_or_admin(pool, user.id).await? {
        return Err(Fallback("confirm root account from enrollment or admin"));
    }
    let root_id = ctx.domain_root_account.id;
    let root = canvas_db::auth_rows::find_account(pool, root_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let settings = canvas_policy::facts::Settings::parse(root.settings.as_deref());
    if settings.truthy("allow_additional_email_at_registration") {
        return Err(Fallback("confirm additional email"));
    }
    if settings.get("password_policy").is_some() {
        return Err(Fallback("confirm password policy"));
    }
    // `self_service_user_merge`: merge candidates need the merge UI
    let site_admin_id = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
    let fenv = canvas_flags::Env {
        pool,
        registry: &ctx.app.flags,
        site_admin_id,
        domain_root_account_id: Some(root_id),
        local: ctx.app.test_mode,
    };
    let target = canvas_flags::Target::account(&fenv, root_id).await?;
    if fenv.feature_enabled(&target, "self_service_user_merge").await?
        && canvas_db::users_rows::channel_has_merge_candidates(pool, &cc.path, &cc.path_type).await?
    {
        return Err(Fallback("confirm merge candidates"));
    }
    // a pre-made login with an auto-generated password is reused by Rails
    if db::user_has_active_pseudonym(pool, root_id, user.id).await? {
        return Err(Fallback("confirm existing pseudonym"));
    }
    let unique_id = if db::active_unique_id_exists(pool, root_id, &cc.path).await? { String::new() } else { cc.path.clone() };
    // `terms_required?` saves the default terms when there are none
    let global_req = canvas_db::settings::get(pool, "terms_required").await?.is_none_or(|v| v == "true");
    let acct_req = settings.get("account_terms_required").is_none() || settings.truthy("account_terms_required");
    canvas_db::auth_rows::ensure_terms_of_service(pool, root_id, !(global_req && acct_req), ctx.clock.now_naive()).await?;
    let terms_required = super::auth::check_require_acceptance_of_terms(pool, root_id, Some(&root), &user).await?;
    Ok(Pending { cc, user, root, unique_id, terms_required })
}

/// `EmailAddressValidator.valid?` for the addresses the port accepts: one
/// `@`, no whitespace, a dotted domain. Anything else goes to Rails.
fn plain_email(s: &str) -> bool {
    let Some((local, domain)) = s.split_once('@') else { return false };
    !local.is_empty()
        && domain.contains('.')
        && !domain.contains('@')
        && s.bytes().all(|b| b.is_ascii_graphic() && !b"<>()[],;:\\\"".contains(&b))
}

async fn confirm_get(State(app): State<AppState>, Path(nonce): Path<String>, req: Request) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| confirm_get_page(req, nonce, headers)).await
}

/// `confirm` for a logged-in user, else the registration form.
async fn confirm_get_page(req: Req, nonce: String, headers: HeaderMap) -> Result<Response, Fallback> {
    if channel_fails(&req.ctx, &nonce).await? {
        return confirm_failed(&req).await;
    }
    if let Some(res) = login_to_confirm(&req, &nonce, &headers).await? {
        return Ok(res);
    }
    if req.ctx.login.is_some() && !req.fullpath.contains('?') {
        return confirm_own_channel(&req, &nonce, &headers).await;
    }
    confirm_page(req, nonce).await
}

/// The `@user.registered? && cc.unconfirmed?` branch when `@current_user ==
/// @user`: confirm the channel, touch the user, and redirect back with a
/// flash (`redirect_back_or_default(user_profile_url(@current_user))`).
async fn confirm_own_channel(req: &Req, nonce: &str, headers: &HeaderMap) -> Result<Response, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let login = req.ctx.login.as_ref().expect("called only with a login");
    let Some(cc) = db::channel_by_code(pool, nonce).await? else {
        return Err(Fallback("confirm no channel"));
    };
    if cc.path_type != "email" || !plain_email(&cc.path) {
        return Err(Fallback("confirm channel type or address"));
    }
    let user = canvas_db::auth_rows::find_user(pool, cc.user_id).await?.ok_or(Fallback::NOT_FOUND)?;
    if user.id != login.user.id || user.workflow_state != "registered" || cc.workflow_state != "unconfirmed" {
        return Err(Fallback("confirm while logged in"));
    }
    // `infer_locale(user:, root_account:)` picks the flash's language
    let root = canvas_db::auth_rows::find_account(pool, req.ctx.domain_root_account.id).await?;
    let english = |l: Option<&str>| l.is_none_or(|l| l.is_empty() || l == "en");
    if !english(user.locale.as_deref()) || !english(root.as_ref().and_then(|r| r.default_locale.as_deref())) {
        return Err(Fallback("confirm while logged in, non-English"));
    }
    // an admin role's root account (`adminable_accounts`) would pick the locale
    if root.is_none() || db::user_has_enrollments_or_admin(pool, user.id).await? {
        return Err(Fallback("confirm while logged in, other root account"));
    }
    if user.preferences.as_deref().is_some_and(|p| p.contains("default_notifications_disabled")) {
        return Err(Fallback("confirm default_notifications_disabled"));
    }
    let key = &req.ctx.app.cookie_key;
    let now_ts = req.ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers(key, headers, now_ts);
    // `redirect_back_or_default`: `session.delete(:return_to) || default`
    let dest = match sess.delete("return_to") {
        None | Some(SessionVal::Nil) => format!("{}/about/{}", req.base_url(), user.id),
        Some(v) => match v.as_str() {
            Some(url) => crate::redirect::location(&req.base_url(), &url),
            None => return Err(Fallback("confirm with non-string return_to")),
        },
    };
    let now = req.ctx.clock.now_naive();
    db::confirm_registered_channel(pool, cc.id, user.id, now)
        .await?
        .ok_or_else(|| Fallback::after_write(Fallback("confirm build_pseudonym_on_confirm")))?;
    // `redirect_to` keeps the flash this request loaded
    sess.flash_keep_set("notice", "Registration confirmed!");
    let mut res = super::modules::redirect_302(&dest, true).map_err(Fallback::after_write)?;
    res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(key, now_ts));
    res.extensions_mut().insert(page::FlashSwept);
    Ok(frame_ancestors(&req.ctx, res))
}

async fn confirm_pseudonym_get(
    State(app): State<AppState>,
    Path((_id, nonce)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| async move {
        if channel_fails(&req.ctx, &nonce).await? {
            return confirm_failed(&req).await;
        }
        if let Some(res) = login_to_confirm(&req, &nonce, &headers).await? {
            return Ok(res);
        }
        confirm_page(req, nonce).await
    })
    .await
}

/// The `@user.registered? && cc.unconfirmed?` branch when `@current_user !=
/// @user`: `session[:return_to] = request.url`, a flash, and a redirect to
/// the login form for the user's first login. `None` for any other branch.
async fn login_to_confirm(req: &Req, nonce: &str, headers: &HeaderMap) -> Result<Option<Response>, Fallback> {
    use super::auth::session_cookie::{SessionVal, marshal_hash};
    let pool = req.ctx.app.db.default_pool();
    let Some(cc) = db::channel_by_code(pool, nonce).await? else { return Ok(None) };
    let user = canvas_db::auth_rows::find_user(pool, cc.user_id).await?.ok_or(Fallback::NOT_FOUND)?;
    if user.workflow_state != "registered" || cc.workflow_state != "unconfirmed" {
        return Ok(None);
    }
    if req.ctx.login.as_ref().is_some_and(|l| l.user.id == user.id) {
        return Ok(None);
    }
    // Cases left to Rails return `None`: the rest of `confirm`'s port
    // proxies a registered user's channel. `params[:enrollment]` picks the
    // root account and `personal_email` adds a channel.
    if req.fullpath.contains('?') {
        return Ok(None);
    }
    // `infer_locale(user:, root_account:)` picks the flash's language
    let root = canvas_db::auth_rows::find_account(pool, req.ctx.domain_root_account.id).await?;
    let english = |l: Option<&str>| l.is_none_or(|l| l.is_empty() || l == "en");
    if !english(user.locale.as_deref()) || !english(root.as_ref().and_then(|r| r.default_locale.as_deref())) {
        return Ok(None);
    }
    // an admin role's root account (`adminable_accounts`) would pick the locale
    if root.is_none() || db::user_has_enrollments_or_admin(pool, user.id).await? {
        return Ok(None);
    }
    let key = &req.ctx.app.cookie_key;
    let now_ts = req.ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers(key, headers, now_ts);
    if sess.get("flash").is_some() {
        return Ok(None);
    }
    // `@user.pseudonym.try(:unique_id)`
    let logins = canvas_db::auth_rows::active_pseudonyms_by_position(pool, user.id).await?;
    // `pseudonym_session: { unique_id: nil }` still writes the key
    let unique_id = logins.first().map_or("", |(_, u, _, _)| u.as_str());
    let base = req.base_url();
    sess.set("return_to", SessionVal::str_utf8(&format!("{base}{}", req.fullpath)));
    sess.set(
        "flash",
        marshal_hash(vec![
            ("discard", SessionVal::Array(Vec::new())),
            ("flashes", marshal_hash(vec![("notice", SessionVal::str_utf8("Please log in to confirm your e-mail address"))])),
        ]),
    );
    let url = format!(
        "{base}/login?expected_user_id={}&pseudonym_session%5Bunique_id%5D={}",
        user.id,
        crate::api::params::cgi_escape(unique_id)
    );
    let mut res = super::modules::redirect_302(&url, true)?;
    res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(key, now_ts));
    Ok(Some(frame_ancestors(&req.ctx, res)))
}

/// `after_action :set_response_headers`' CSP on a redirect.
fn frame_ancestors(ctx: &crate::Ctx, mut res: Response) -> Response {
    let host = super::modules::default_host(ctx).unwrap_or_default();
    if let Ok(v) = axum::http::HeaderValue::from_str(&format!("frame-ancestors 'self' {host};")) {
        res.headers_mut().insert("content-security-policy", v);
    }
    res
}

/// `confirm`'s `failed = true` before it loads anything: no unretired,
/// non-push channel has the nonce, or it's an email channel whose path
/// `EmailAddressValidator` rejects. An address only Mail can decide goes on
/// to `plain_email`, which refuses it.
async fn channel_fails(ctx: &crate::Ctx, nonce: &str) -> Result<bool, Fallback> {
    let Some(cc) = db::channel_by_code(ctx.app.db.default_pool(), nonce).await? else {
        return Ok(true);
    };
    if cc.path_type != "email" {
        return Ok(false);
    }
    Ok(super::users::email_address_valid(&cc.path) == Some(false))
}

/// `image_tag("login/canvas-logo@2x.png")`'s fingerprinted path.
fn login_logo() -> Result<String, Fallback> {
    assets::get()
        .ok()
        .and_then(|a| a.url_for("images/login/canvas-logo@2x.png"))
        .ok_or(Fallback("asset login logo"))
}

/// `render :confirm_failed, status: :bad_request`.
async fn confirm_failed(req: &Req) -> Result<Response, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let shell = if req.ctx.login.is_some() { Shell::load(req).await? } else { Shell::load_anonymous(req).await? };
    let logo = login_logo()?;
    let feedback = if canvas_db::settings::get(pool, "show_feedback_link").await?.as_deref() == Some("true") {
        let root = canvas_db::auth_rows::find_account(pool, req.ctx.domain_root_account.id).await?;
        let settings = canvas_policy::facts::Settings::parse(root.as_ref().and_then(|r| r.settings.as_deref()));
        let name = settings.str("help_link_name").unwrap_or("Help");
        format!(
            "      <p>\n      {}\n",
            html_escape(&format!(
                "If you keep having problems, click the \"{name}\" link below to search the guides\n      or to let us know what's going on."
            ))
        )
    } else {
        String::new()
    };
    let content = format!(
        "\n\n<div id=\"modal-box\" class=\"ic-Login-confirmation\">\n  <header class=\"ic-Login-confirmation__header\">\n    <img class=\"ic-Login-confirmation__logo\" alt=\"Canvas by Instructure\" src=\"{logo}\" />\n  </header>\n  <div class=\"ic-Login-confirmation__content\">\n    <h2 class=\"ic-Login-confirmation__headline\">\n      Problem with Registration\n    </h2>\n    <p>It looks like you may have already confirmed your registration.  Try\n    <a href=\"{login}\"><b>logging in</b></a>\n    with the email address and password you registered.  If you can&#39;t remember\n    your password, click the &quot;Forgot Password&quot; link and you should get a new link\n    that you can use to log in and re-set your password.</p>\n{feedback}    </p>\n  </div>\n</div>\n",
        logo = html_escape(&logo),
        login = html_escape(&format!("{}/login", req.base_url())),
    );
    let page = Page {
        title: Some("Registration Confirmation Failed".into()),
        // `!cc` skips the action's `js_env`
        js_env_from_view: true,
        css_bundles: vec!["login_confirm"],
        no_headers: true,
        body_classes: vec!["full-width", "modal", "body--login-confirmation"],
        content,
        ..Page::default()
    };
    let mut res = page::render(req, &shell, page).await?;
    *res.status_mut() = StatusCode::BAD_REQUEST;
    Ok(res)
}

/// `communication_channels/confirm.html.erb`: the registration form alone.
async fn confirm_page(req: Req, nonce: String) -> Result<Response, Fallback> {
    if req.fullpath.contains('?') {
        return Err(Fallback("confirm query parameters"));
    }
    let params = api::Params::from_query("");
    let p = load_pending(&req.ctx, &nonce, &params, req.ctx.login.is_some()).await?;
    let pool = req.ctx.app.db.default_pool();
    // `@pseudonym.account.default_time_zone`
    if p.root.default_time_zone.as_deref().is_some_and(|z| z != "Etc/UTC") {
        return Err(Fallback("confirm account time zone"));
    }
    let is_default = canvas_db::accounts::special(pool, "default").await?.is_some_and(|a| a.id == p.root.id);
    let shell = Shell::load_anonymous(&req).await?;
    let logo = login_logo()?;
    let action = format!("{}/register/{}", req.base_url(), nonce);
    let uid_disabled = if p.unique_id.is_empty() { "" } else { "disabled=\"disabled\" " };
    let mut tz = String::from("<select name=\"user[time_zone]\" id=\"user_time_zone\">");
    for (value, label, sep) in TIME_ZONES {
        if *sep {
            tz.push_str(&format!("<option value=\"\" disabled=\"disabled\">{}</option>\n", html_escape(label)));
        } else if *value == "UTC" {
            tz.push_str(&format!("<option selected=\"selected\" value=\"UTC\">{}</option>\n", html_escape(label)));
        } else {
            tz.push_str(&format!("<option value=\"{}\">{}</option>\n", html_escape(value), html_escape(label)));
        }
    }
    tz.push_str("</select>");
    let subscribe = if is_default {
        "\n      <div class=\"control-group\">\n        <div class=\"controls\">\n          <label for=\"user_subscribe_to_emails\" class=\"checkbox\">\n            <input name=\"user[subscribe_to_emails]\" type=\"hidden\" value=\"0\" autocomplete=\"off\" /><input type=\"checkbox\" value=\"1\" checked=\"checked\" name=\"user[subscribe_to_emails]\" id=\"user_subscribe_to_emails\" />\n            I want to receive information, news and tips from Instructure\n          </label>\n        </div>\n      </div>\n"
    } else {
        "\n"
    };
    let mut js_bundles = vec!["registration_confirmation"];
    let terms = if p.terms_required {
        js_bundles.push("terms_of_service_modal");
        "\n            <div class=\"terms-of-service__register\">\n              <label for=\"user_terms_of_use\" class=\"checkbox\">\n                <input name=\"user[terms_of_use]\" type=\"hidden\" value=\"0\" autocomplete=\"off\" /><input type=\"checkbox\" value=\"1\" name=\"user[terms_of_use]\" id=\"user_terms_of_use\" />\n                I agree to the\n              </label>\n              <span class=\"terms_of_service_link terms-of-service__link\"></span>\n            </div>\n"
    } else {
        "\n"
    };
    let content = format!(
        "\n\n<div id=\"modal-box\" class=\"ic-Login-confirmation\">\n  <header class=\"ic-Login-confirmation__header\">\n    <img class=\"ic-Login-confirmation__logo\" alt=\"Canvas by Instructure\" src=\"{logo}\" />\n  </header>\n  <div class=\"ic-Login-confirmation__content\">\n  <h2 class=\"ic-Login-confirmation__headline\">Welcome Aboard!</h2>\n\n    <form id=\"registration_confirmation_form\" class=\"form-horizontal bootstrap-form\" style=\"\" action=\"{action}\" accept-charset=\"UTF-8\" method=\"post\"><input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" />\n      <p class=\"instructions\">In order to set up your account, we&#39;ll need a little more information.</p>\n      <input type=\"hidden\" name=\"register\" value=\"1\"/>\n      <div class=\"control-group\">\n        <label class=\"control-label\" for=\"pseudonym_unique_id\">Login:</label>\n        <div class=\"controls\" style=\"padding-top: 5px\">\n          <input {uid_disabled}type=\"text\" value=\"{uid}\" name=\"pseudonym[unique_id]\" id=\"pseudonym_unique_id\" />\n        </div>\n      </div>\n      <div class=\"control-group\">\n        <label class=\"control-label\" for=\"pseudonym_password\">\n          Password: *\n        </label>\n        <div class=\"controls\">\n          <input value=\"\" required=\"required\" type=\"password\" name=\"pseudonym[password]\" id=\"pseudonym_password\" />\n        </div>\n      </div>\n      <div class=\"control-group\">\n        <label class=\"control-label\" for=\"user_time_zone\">Time Zone:</label>\n        <div class=\"controls\">\n          {tz}\n        </div>\n      </div>\n{subscribe}      <div class=\"control-group\">\n        <div class=\"controls\">\n{terms}        </div>\n      </div>\n      <div class=\"control-group\">\n        <div class=\"controls\">\n          <button type=\"submit\" class=\"btn btn-primary\">Register</button>\n        </div>\n      </div>\n</form>  \n  </div>\n</div>\n",
        logo = html_escape(&logo),
        action = html_escape(&action),
        uid = html_escape(&p.unique_id),
    );
    let mut env = Map::new();
    env.insert("PASSWORD_POLICY".into(), json!({ "minimum_character_length": "8", "maximum_login_attempts": "10" }));
    let page = Page {
        title: Some("Register Email".into()),
        js_bundles,
        css_bundles: vec!["login_confirm"],
        no_headers: true,
        body_classes: vec!["full-width", "modal", "body--login-confirmation"],
        env,
        content,
        ..Page::default()
    };
    page::render(&req, &shell, page).await
}

async fn confirm_post(State(app): State<AppState>, Path(nonce): Path<String>, req: Request) -> Response {
    let headers = req.headers().clone();
    let peer = crate::remote_ip::peer(&req);
    api::serve(app, req, move |call| confirm_register(call, nonce, headers, peer)).await
}

fn err(attr: &str, ty: &str, message: &str) -> Value {
    json!({ "attribute": attr, "message": message, "type": ty })
}

/// The `register` branch of `confirm` (the form's XHR, JSON format).
async fn confirm_register(
    call: Call,
    nonce: String,
    headers: HeaderMap,
    peer: Option<std::net::IpAddr>,
) -> Result<Response, Fallback> {
    let accepts_json = crate::api::format::negotiated_accept(&headers).is_some_and(|a| a.starts_with("application/json"));
    if accepts_json && channel_fails(&call.ctx, &nonce).await? {
        // `format.json { render json: {}, status: :bad_request }`
        let mut res = call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({})));
        let h = res.headers_mut();
        h.append(header::SET_COOKIE, fresh_csrf_cookie().1);
        h.insert(header::PRAGMA, axum::http::HeaderValue::from_static("no-cache"));
        h.insert(header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-store"));
        return Ok(res);
    }
    if call.params.get("register").is_none() {
        return Err(Fallback("confirm POST without register"));
    }
    if !accepts_json && channel_fails(&call.ctx, &nonce).await? {
        return Err(Fallback("confirm HTML failure page"));
    }
    let pool = call.ctx.app.db.default_pool();
    let p = load_pending(&call.ctx, &nonce, &call.params, call.ctx.login.is_some()).await?;
    let now = call.ctx.clock.now_naive();

    // user attributes
    let time_zone = match call.params.get("user[time_zone]") {
        None => None,
        Some(z) if TIME_ZONES.iter().any(|(v, _, sep)| !sep && *v == z) => Some(z.to_string()),
        Some(_) => return Err(Fallback("confirm unknown time zone")),
    };
    let subscribe = match call.params.get("user[subscribe_to_emails]") {
        None => None,
        Some("1" | "true") => Some(true),
        Some("0" | "false") => Some(false),
        Some(_) => return Err(Fallback("confirm subscribe_to_emails value")),
    };
    let terms_accepted = matches!(call.params.get("user[terms_of_use]"), Some("1" | "true"));
    let mut user_errors = Map::new();
    if p.terms_required && !terms_accepted {
        user_errors.insert("terms_of_use".into(), json!([err("terms_of_use", "accepted", "must be accepted")]));
    }

    // pseudonym attributes
    let password = call.params.get("pseudonym[password]");
    let unique_id = if p.unique_id.is_empty() {
        call.params.get("pseudonym[unique_id]").unwrap_or("").to_string()
    } else {
        p.unique_id.clone()
    };
    if unique_id.is_empty() || !unique_id.is_ascii() || unique_id.chars().any(char::is_control) || unique_id.len() > 100 {
        return Err(Fallback("confirm unique_id validation"));
    }
    if canvas_db::users_rows::unique_id_taken(pool, p.root.id, &unique_id).await? {
        return Err(Fallback("confirm unique_id taken"));
    }
    let mut ps_errors = Map::new();
    match password {
        None => return Err(Fallback("confirm without password")),
        Some(pw) => {
            if let Some(codes) = super::auth::validate_password_policy(&call.ctx, &p.root, pw).await? {
                let list: Vec<Value> = codes.iter().map(|c| err("password", c, c)).collect();
                ps_errors.insert("password".into(), Value::Array(list));
            }
        }
    }
    if !user_errors.is_empty() || !ps_errors.is_empty() {
        if !accepts_json {
            return Err(Fallback("confirm HTML errors page"));
        }
        let mut res = call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "errors": { "user": user_errors, "pseudonym": ps_errors } }),
        ));
        res.headers_mut().append(header::SET_COOKIE, fresh_csrf_cookie().1);
        return Ok(res);
    }
    let password = password.unwrap_or_default();

    let new_cc = unique_id != p.cc.path && plain_email(&unique_id);
    // only the new login channel broadcasts (`send_confirmation!`)
    if new_cc
        && canvas_db::users_rows::notifications_exist(pool, &["Confirm Email Communication Channel", "Confirm Registration"])
            .await?
    {
        return Err(Fallback("confirm new login channel notification"));
    }
    if new_cc && db::user_email_channel_exists(pool, p.user.id, &unique_id).await? {
        return Err(Fallback("confirm login channel exists"));
    }
    if unique_id != p.cc.path && !new_cc && unique_id.contains('@') {
        return Err(Fallback("confirm unusual login address"));
    }
    let preferences = if p.terms_required {
        if p.user.preferences.as_deref().is_some_and(|s| !matches!(s.trim(), "" | "--- {}")) {
            return Err(Fallback("confirm terms with other preferences"));
        }
        Some(yaml::encode(&Yaml::Hash(vec![(
            Yaml::Symbol("accepted_terms".into()),
            Yaml::Time(yaml_time(now)),
        )])))
    } else {
        None
    };
    // `redirect_with_success_flash`'s target and the session cookie key,
    // checked before anything is written
    if p.cc.confirmation_redirect.is_some() {
        return Err(Fallback("confirm confirmation_redirect"));
    }
    let key = &call.ctx.app.cookie_key;
    let now_ts = call.ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers_with_expiry(key, &headers, now_ts, call.ctx.session_expire_after);
    // the HTML answer's `redirect_back_or_default(dashboard_url)`
    let return_to = match sess.get("return_to") {
        None | Some(SessionVal::Nil) => None,
        Some(v) => match v.as_str() {
            Some(url) => Some(url),
            None if accepts_json => None,
            None => return Err(Fallback("confirm with non-string return_to")),
        },
    };
    let salt = friendly_token(20);
    let persistence = random_hex(64);
    let remote_ip = crate::remote_ip::remote_ip(&headers, peer).map(|ip| ip.to_string());
    let new_cc_code = new_cc.then(|| canvas_slug(None, 25));
    let spt_salt = random_hex(8);
    // the remember-me cookie that would carry this token is never sent (as
    // in Rails' test responses), so the stored digest is never checked
    let spt_crypted = scrypt_encrypt(&random_hex(32), &spt_salt);
    let pseudonym_id = db::register(
        pool,
        &db::Registration {
            user_id: p.user.id,
            root_id: p.root.id,
            cc_id: p.cc.id,
            time_zone: time_zone.as_deref(),
            subscribe_to_emails: subscribe,
            preferences: preferences.as_deref(),
            unique_id: &unique_id,
            unique_id_normalized: &unique_id.to_lowercase(),
            crypted_password: &scrypt_encrypt(password, &salt),
            password_salt: &salt,
            persistence_token: &persistence,
            single_access_token: &friendly_token(20),
            perishable_token: &friendly_token(20),
            remote_ip: remote_ip.as_deref(),
            new_cc_code: new_cc_code.as_deref(),
            spt_salt: &spt_salt,
            spt_crypted: &spt_crypted,
            now,
        },
    )
    .await?;
    // the account association's `user.update_root_account_ids_later`
    if canvas_db::settings::get(pool, "sync_root_account_ids_on_user_records").await?.is_none_or(|v| v == "true") {
        let job = canvas_jobs::ruby::RubyJob::PerformableMethod(
            canvas_jobs::ruby::PerformableMethod::on_record("User", p.user.id, "update_root_account_ids")
                .sender(canvas_jobs::ruby::Sender::SelfObject),
        );
        let default_shard_id = canvas_db::default_shard_id(pool).await?;
        let opts = canvas_jobs::ruby::RubyOptions {
            max_attempts: 5,
            shard_id: canvas_jobs::ruby::shard_id_from_default(default_shard_id),
            ..canvas_jobs::ruby::RubyOptions::default()
        };
        let mut conn = pool.acquire().await?;
        canvas_jobs::ruby::enqueue(&mut conn, &job, &opts, now)
            .await
            .map_err(Fallback::after_write)?;
    }

    // `reset_session_saving_keys(:return_to)`, then the `PseudonymSession` login
    sess.reset_saving_keys(&["return_to"]);
    sess.set_str("pseudonym_credentials", &persistence);
    sess.set_i64("pseudonym_credentials_id", pseudonym_id);
    // `redirect_with_success_flash`
    let url = format!("{}/", call.origin);
    let mut res = if accepts_json {
        call.json(json!({ "url": url }))
    } else {
        sess.delete("return_to");
        sess.flash_set("notice", "Registration confirmed!");
        let dest = return_to.map_or(url, |r| crate::redirect::location(&call.origin, &r));
        let res = super::modules::redirect_302(&dest, true).map_err(Fallback::after_write)?;
        frame_ancestors(&call.ctx, res)
    };
    res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(key, now_ts));
    res.headers_mut().append(header::SET_COOKIE, fresh_csrf_cookie().1);
    Ok(res)
}

/// A UTC `Time` as `preferences` YAML stores it.
fn yaml_time(t: chrono::NaiveDateTime) -> yaml::Time {
    use chrono::{Datelike, Timelike};
    yaml::Time {
        year: t.year(),
        month: t.month() as u8,
        day: t.day() as u8,
        hour: t.hour() as u8,
        min: t.minute() as u8,
        sec: t.second() as u8,
        nsec: t.nanosecond(),
        utc: true,
        utc_offset: 0,
    }
}

