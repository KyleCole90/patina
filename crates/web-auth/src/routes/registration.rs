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

use super::accounts::settings_data::zone_options;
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
mod podcast;
mod plugin_validators;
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

struct Pending {
    cc: db::ConfirmChannel,
    user: canvas_db::auth_rows::AuthUserRow,
    root: canvas_db::auth_rows::AuthAccountRow,
    unique_id: String,
    terms_required: bool,
    personal_email: bool,
    candidates: Vec<db::MergeLogin>,
    registration_form: bool,
    invitation: Option<db::Invitation>,
    existing_login: Option<i64>,
    policy: Value,
    notice: String,
}

enum Confirmation {
    Failed,
    Redirect(Response),
    Register(Pending),
}

async fn confirmation(
    req: &Req,
    nonce: &str,
    params: &api::Params,
    parts: &axum::http::request::Parts,
    peer: Option<std::net::IpAddr>,
) -> Result<Confirmation, Fallback> {
    let headers = &parts.headers;
    let ctx = &req.ctx;
    let pool = ctx.app.db.default_pool();
    let Some(cc) = db::channel_by_code(pool, nonce).await? else {
        return Ok(Confirmation::Failed);
    };
    let domain_id = ctx.domain_root_account.id;
    let domain = canvas_db::auth_rows::find_account(pool, domain_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let settings = canvas_policy::facts::Settings::parse(domain.settings.as_deref());
    let personal_email = settings.truthy("allow_additional_email_at_registration");
    let personal = params.get("pseudonym[personal_email]").filter(|v| personal_email && !v.trim().is_empty());
    for address in (cc.path_type == "email").then_some(cc.path.as_str()).into_iter().chain(personal) {
        if !super::users::mail_address_valid(address) {
            return Ok(Confirmation::Failed);
        }
    }
    let user = canvas_db::auth_rows::find_user(pool, cc.user_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let pending = user.workflow_state == "creation_pending";
    let invitation = match params.get("enrollment").filter(|v| !v.trim().is_empty()) {
        Some(uuid) => db::invitation(pool, user.id, uuid).await?,
        None => None,
    };
    let pre_registered = user.workflow_state == "pre_registered";
    let root_id = if let Some(invite) = &invitation {
        invite.root_id
    } else if pre_registered && let Some(id) = db::first_login_account(pool, user.id).await? {
        id
    } else {
        db::confirmation_root(pool, user.id, pending).await?.unwrap_or(domain_id)
    };
    let root = canvas_db::auth_rows::find_account(pool, root_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let (locale, _) = page::locale::sources(
        ctx, req.accept_language.as_deref(), None, None,
        Some((user.id, user.locale.as_deref(), None)), root.default_locale.as_deref(),
    ).await?;
    let notice = crate::i18n::t(&locale, "communication_channels.confirm.notices.registration_confirmed", "Registration confirmed!", &[]);
    if user.workflow_state == "registered" && cc.workflow_state == "unconfirmed" {
        let extra = prepare_email(ctx, user.id, personal, true).await?;
        let res = if ctx.login.as_ref().is_some_and(|login| login.user.id == user.id) {
            confirm_own_channel(req, headers, &cc, &user, &notice, peer, extra.as_ref()).await?
        } else {
            let response = login_to_confirm(req, headers, &user, &locale).await?;
            if extra.is_some() {
                db::finish_confirmation(pool, None, extra.as_ref(), ctx.clock.now_naive()).await?;
            }
            response
        };
        return Ok(Confirmation::Redirect(res));
    }
    let site_admin_id = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
    let fenv = canvas_flags::Env {
        pool,
        registry: &ctx.app.flags,
        site_admin_id,
        domain_root_account_id: Some(domain_id),
        local: ctx.app.test_mode,
    };
    let target = canvas_flags::Target::account(&fenv, domain_id).await?;
    let registered = user.workflow_state == "registered";
    let current = ctx.login.as_ref().map(|l| l.user.id);
    let mut candidates = Vec::new();
    if fenv.feature_enabled(&target, "self_service_user_merge").await? {
        candidates = db::merge_logins(pool, &cc, root_id, current.filter(|id| !registered && *id != user.id)).await?;
        candidates.sort_by_cached_key(|p| {
            use canvas_core::icu_collation::collation_key;
            (Some(p.user_id) != current, collation_key(&p.name), p.user_id, collation_key(&p.account_name))
        });
        if let Some(login) = ctx.login.as_ref().filter(|l| candidates.iter().any(|p| p.user_id == l.user.id)) {
            if params.get("confirm").is_some_and(|v| !v.trim().is_empty()) {
                let response = confirmation_success(req, headers, &cc, login.user.id, invitation.as_ref(), &notice)?;
                let now = ctx.clock.now_naive();
                let confirmation = db::MergeConfirmation {
                    channel_id: cc.id,
                    notifications_disabled: notifications_disabled(&user),
                    acceptance: plan_registration_invite(pool, invitation.as_ref(), now).await?,
                };
                super::users::merge::merge_users(
                    &api_call(req), parts, login.user.id, user.id, login.user.id, Some(&confirmation),
                ).await?;
                if let Some(plan) = &confirmation.acceptance {
                    super::enrollments::api::finish_invitation(pool, plan, now).await.map_err(Fallback::after_write)?;
                }
                return Ok(Confirmation::Redirect(response));
            }
        }
    }
    if pre_registered && cc.workflow_state == "active" {
        if !canvas_db::auth_admin_rows::has_active_pseudonym_in_account(pool, root_id, user.id).await? {
            return Ok(Confirmation::Failed);
        }
        let extra = prepare_email(ctx, user.id, personal, true).await?;
        let response = confirmation_success(req, headers, &cc, user.id, invitation.as_ref(), &notice)?;
        let changed = db::finish_confirmation(pool, Some(user.id), extra.as_ref(), ctx.clock.now_naive()).await?;
        super::users::merge::refresh_root_ids(&api_call(req), user.id, changed).await.map_err(Fallback::after_write)?;
        return Ok(Confirmation::Redirect(response));
    }
    let transfer = registered && current.is_some_and(|id| id != user.id) && invitation.is_some();
    if transfer && params.get("transfer_enrollment").is_some_and(|v| !v.trim().is_empty())
        && let Some(target) = current
    {
        let now = ctx.clock.now_naive();
        let Some(mut plan) = plan_registration_invite(pool, invitation.as_ref(), now).await? else {
            return Ok(Confirmation::Failed);
        };
        let response = confirmation_success(req, headers, &cc, target, invitation.as_ref(), &notice)?;
        plan.enrollment.user_id = target;
        db::transfer_invitation(pool, user.id, &plan, now).await?;
        finish_registration_invite(pool, &plan, now).await.map_err(Fallback::after_write)?;
        return Ok(Confirmation::Redirect(response));
    }
    if !transfer && (registered || (!pending && !pre_registered) || cc.workflow_state != "unconfirmed") && candidates.is_empty() {
        return Ok(Confirmation::Failed);
    }
    // A pre-made login with an auto-generated password is reused by Rails.
    let (existing_login, unique_id) = match db::automatic_login(pool, root_id, user.id).await? {
        Some((id, login)) => (Some(id), login),
        None if pre_registered && candidates.is_empty() => return Ok(Confirmation::Failed),
        None if db::active_unique_id_exists(pool, root_id, &cc.path).await? => (None, String::new()),
        None => (None, cc.path.clone()),
    };
    let registration_form = !registered && (pending || existing_login.is_some());
    let terms_required = if registration_form {
    // `terms_required?` saves the default terms when there are none
    let global_req = canvas_db::settings::get(pool, "terms_required").await?.is_none_or(|v| v == "true");
    let acct_req = settings.get("account_terms_required").is_none() || settings.truthy("account_terms_required");
    canvas_db::auth_rows::ensure_terms_of_service(pool, domain_id, !(global_req && acct_req), ctx.clock.now_naive()).await?;
    super::auth::check_require_acceptance_of_terms(pool, domain_id, Some(&domain), &user).await?
    } else { false };
    let policy = super::auth::pseudonyms::account_password_policy_json(domain.settings.as_deref());
    Ok(Confirmation::Register(Pending {
        cc, user, root, unique_id, terms_required, personal_email, registration_form, candidates, invitation, existing_login, policy, notice,
    }))
}

/// Plan the broadcast before any write, then save channel, message and
/// delivery job inside the registration transaction.
async fn prepare_email(
    ctx: &crate::Ctx,
    user_id: i64,
    address: Option<&str>,
    personal: bool,
) -> Result<Option<db::RegistrationEmail>, Fallback> {
    use canvas_db::confirmations_store as store;
    let Some(path) = address else { return Ok(None) };
    let pool = ctx.app.db.default_pool();
    let existing = db::email_channel(pool, user_id, path).await?;
    if personal && existing.is_some() {
        return Ok(None);
    }
    let mut user = store::user(pool, user_id).await?.ok_or(Fallback::NOT_FOUND)?;
    if personal {
        user.workflow_state = "registered".into();
    }
    let channel = existing.unwrap_or_else(|| store::ConfirmChannel {
        id: 0, path: path.to_owned(),
        path_type: if personal { "personal_email" } else { "email" }.into(),
        workflow_state: "unconfirmed".into(), bounce_count: 0,
        confirmation_code: Some(canvas_slug(None, 25)), confirmation_sent_count: 0,
        build_pseudonym_on_confirm: None,
    });
    let mut sending = channel.clone();
    if sending.workflow_state == "retired" {
        sending.workflow_state = "unconfirmed".into();
    }
    let message = if sending.workflow_state == "unconfirmed" {
        super::users::confirmations::message(ctx, &user, &sending).await?
    } else {
        None
    };
    Ok(Some(db::RegistrationEmail { channel, user, message }))
}

fn confirmation_success(
    req: &Req,
    headers: &HeaderMap,
    cc: &db::ConfirmChannel,
    user_id: i64,
    invitation: Option<&db::Invitation>,
    notice: &str,
) -> Result<Response, Fallback> {
    let origin = req.base_url();
    let key = &req.ctx.app.cookie_key;
    let now = req.ctx.clock.now().timestamp();
    let mut session = SessionHash::from_headers(key, headers, now);
    let url = invitation.map(|i| format!("{origin}/courses/{}", i.course_id)).or_else(|| {
        cc.confirmation_redirect.as_deref().and_then(|url| {
            crate::ruby_uri::append_query_pair(url, "current_user_id", &user_id.to_string())
        })
    }).unwrap_or_else(|| format!("{origin}/"));
    if crate::api::format::negotiated_accept(headers).is_some_and(|a| a.starts_with("application/json")) {
        return Ok(axum::response::IntoResponse::into_response(axum::Json(json!({ "url": url }))));
    }
    let dest = if invitation.is_none() {
        session.delete("return_to").and_then(|v| v.as_str()).unwrap_or(url)
    } else { url };
    session.flash_keep_set("notice", notice);
    let mut res = super::modules::redirect_302(&crate::redirect::location(&origin, &dest), true)?;
    res.headers_mut().append(header::SET_COOKIE, session.to_set_cookie(key, now));
    res.extensions_mut().insert(page::FlashSwept);
    Ok(page::frame_ancestors(res, &super::modules::default_host(&req.ctx).unwrap_or_default()))
}

async fn finish_registration_invite(
    pool: &canvas_db::PgPool,
    plan: &canvas_db::enrollments_store::InvitationAcceptance,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    super::enrollments::api::finish_invitation(pool, plan, now).await?;
    let enrollment = &plan.enrollment;
    if enrollment.kind == "StudentEnrollment" {
        canvas_db::grade_calculator::recompute_final_score(
            pool, &[enrollment.user_id], enrollment.course_id, now, Default::default(),
        ).await?;
    }
    Ok(())
}

async fn plan_registration_invite(
    pool: &canvas_db::PgPool,
    invitation: Option<&db::Invitation>,
    now: chrono::NaiveDateTime,
) -> Result<Option<canvas_db::enrollments_store::InvitationAcceptance>, Fallback> {
    match invitation {
        Some(i) => super::enrollments::api::plan_invitation(pool, i.course_id, i.enrollment_id, now).await,
        None => Ok(None),
    }
}

/// The API-call view of this page request, for the users routes' helpers.
fn api_call(req: &Req) -> api::Call {
    api::Call { ctx: req.ctx.clone(), params: req.params.clone(), enc: api::Encoding::default(), origin: req.base_url() }
}

fn notifications_disabled(user: &canvas_db::auth_rows::AuthUserRow) -> bool {
    canvas_policy::facts::Settings::parse(user.preferences.as_deref()).truthy("default_notifications_disabled")
}

async fn confirm_get(State(app): State<AppState>, Path(nonce): Path<String>, req: Request) -> Response {
    let peer = crate::remote_ip::peer(&req);
    let (parts, body) = req.into_parts();
    let req = Request::from_parts(parts.clone(), body);
    page::serve(app, req, move |req| confirm_get_page(req, nonce, parts, peer)).await
}

/// `confirm` for a logged-in user, else the registration form.
async fn confirm_get_page(req: Req, nonce: String, parts: axum::http::request::Parts, peer: Option<std::net::IpAddr>) -> Result<Response, Fallback> {
    match confirmation(&req, &nonce, &req.params, &parts, peer).await? {
        Confirmation::Failed => confirm_failed(&req).await,
        Confirmation::Redirect(res) => Ok(res),
        Confirmation::Register(p) => confirm_page(req, nonce, p).await,
    }
}

async fn confirmation_login(
    ctx: &crate::Ctx,
    build: bool,
    remote_ip: Option<std::net::IpAddr>,
) -> Result<Option<db::ConfirmationLogin>, Fallback> {
    if !build { return Ok(None); }
    Ok(Some(db::ConfirmationLogin {
        account_id: crate::site_admin::default_id(ctx).await?,
        persistence: random_hex(64),
        single_access: friendly_token(20),
        perishable: friendly_token(20),
        remote_ip: remote_ip.map(|ip| ip.to_string()),
    }))
}

/// redirect_to dispatches non-strings to polymorphic_url, which calls
/// to_model on its record argument.
fn invalid_return_to(value: &SessionVal) -> Fallback {
    let receiver = match value {
        SessionVal::Int(_) => "an instance of Integer",
        SessionVal::Float(_) => "an instance of Float",
        SessionVal::Symbol(_) => "an instance of Symbol",
        SessionVal::Time(..) => "an instance of Time",
        SessionVal::Bool(true) => "true",
        SessionVal::Bool(false) => "false",
        SessionVal::Hash(..) => "an instance of Hash",
        SessionVal::Array(items) => match items.last() {
            Some(last) => return invalid_return_to(last),
            None => return Fallback::raised("ArgumentError", "Nil location provided. Can't build URI.".into()),
        },
        _ => "nil",
    };
    Fallback::raised("NoMethodError", format!("undefined method 'to_model' for {receiver}"))
}

/// Registered users confirming their own channel return to their profile.
async fn confirm_own_channel(
    req: &Req,
    headers: &HeaderMap,
    cc: &db::ConfirmChannel,
    user: &canvas_db::auth_rows::AuthUserRow,
    notice: &str,
    peer: Option<std::net::IpAddr>,
    extra: Option<&db::RegistrationEmail>,
) -> Result<Response, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let key = &req.ctx.app.cookie_key;
    let now_ts = req.ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers(key, headers, now_ts);
    // `redirect_back_or_default`: `session.delete(:return_to) || default`
    let dest = match sess.delete("return_to") {
        None | Some(SessionVal::Nil | SessionVal::Bool(false)) => format!("{}/about/{}", req.base_url(), user.id),
        Some(v) => match v.as_str() {
            Some(url) => crate::redirect::location(&req.base_url(), &url),
            None => return Err(invalid_return_to(&v)),
        },
    };
    let now = req.ctx.clock.now_naive();
    let login = confirmation_login(&req.ctx, cc.build_pseudonym_on_confirm == Some(true), crate::remote_ip::remote_ip(headers, peer)).await?;
    db::confirm_registered_channel(pool, cc.id, user.id, notifications_disabled(user), extra, login.as_ref(), now).await?;
    // `redirect_to` keeps the flash this request loaded
    sess.flash_keep_set("notice", notice);
    let mut res = super::modules::redirect_302(&dest, true).map_err(Fallback::after_write)?;
    res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(key, now_ts));
    res.extensions_mut().insert(page::FlashSwept);
    Ok(page::frame_ancestors(res, &super::modules::default_host(&req.ctx).unwrap_or_default()))
}

async fn confirm_pseudonym_get(
    State(app): State<AppState>,
    Path((_id, nonce)): Path<(String, String)>,
    req: Request,
) -> Response {
    let peer = crate::remote_ip::peer(&req);
    let (parts, body) = req.into_parts();
    let req = Request::from_parts(parts.clone(), body);
    page::serve(app, req, move |req| confirm_get_page(req, nonce, parts, peer)).await
}

async fn login_to_confirm(
    req: &Req,
    headers: &HeaderMap,
    user: &canvas_db::auth_rows::AuthUserRow,
    locale: &str,
) -> Result<Response, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let key = &req.ctx.app.cookie_key;
    let now_ts = req.ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers(key, headers, now_ts);
    // `@user.pseudonym.try(:unique_id)`
    let logins = canvas_db::auth_rows::active_pseudonyms_by_position(pool, user.id).await?;
    // `pseudonym_session: { unique_id: nil }` still writes the key
    let unique_id = logins.first().map_or("", |(_, u, _, _)| u.as_str());
    let base = req.base_url();
    sess.set("return_to", SessionVal::str_utf8(&format!("{base}{}", req.fullpath)));
    let notice = crate::i18n::t(locale, "communication_channels.confirm.notices.login_to_confirm",
        "Please log in to confirm your e-mail address", &[]);
    sess.flash_keep_set("notice", &notice);
    let url = format!(
        "{base}/login?expected_user_id={}&pseudonym_session%5Bunique_id%5D={}",
        user.id,
        crate::api::params::cgi_escape(unique_id)
    );
    let mut res = super::modules::redirect_302(&url, true)?;
    res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(key, now_ts));
    res.extensions_mut().insert(page::FlashSwept);
    Ok(page::frame_ancestors(res, &super::modules::default_host(&req.ctx).unwrap_or_default()))
}

/// `image_tag("login/canvas-logo@2x.png")`'s fingerprinted path.
fn login_logo(scheme: &str) -> Result<String, Fallback> {
    assets::get()
        .ok()
        .and_then(|a| a.url_for_tag(scheme, "images/login/canvas-logo@2x.png"))
        .ok_or(Fallback::TEMPLATE_ERROR)
}

/// `render :confirm_failed, status: :bad_request`.
async fn confirm_failed(req: &Req) -> Result<Response, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let shell = if req.ctx.login.is_some() { Shell::load(req).await? } else { Shell::load_anonymous(req).await? };
    let logo = login_logo(&req.scheme)?;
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

/// communication_channels/confirm: one choice per user, with a second
/// choice of account only when there is no login on the invitation root.
fn merge_choices(p: &Pending, nonce: &str, login_url: &str, current: Option<i64>) -> String {
    use std::fmt::Write;
    let enrollment = p.invitation.as_ref().map(|i|
        format!("&enrollment={}", api::params::cgi_escape(&i.uuid))).unwrap_or_default();
    let link = |login: &db::MergeLogin| {
        html_escape(&if Some(login.user_id) == current {
            format!("/register/{nonce}?confirm=1{enrollment}")
        } else {
            format!("{login_url}{enrollment}&expected_user_id={}&pseudonym_session%5Bunique_id%5D={}",
                login.user_id, api::params::cgi_escape(&login.unique_id))
        })
    };
    let friendly = |login: &db::MergeLogin| {
        let conflicts = p.candidates.iter().filter(|l| l.user_id != login.user_id && l.name == login.name);
        let mut name = html_escape(&login.name);
        if conflicts.clone().any(|l| l.account_id != login.account_id) {
            let _ = write!(name, " ({} - {})", html_escape(&login.account_name), html_escape(&login.unique_id));
        } else if conflicts.count() > 0 {
            let _ = write!(name, " ({})", html_escape(&login.unique_id));
        }
        name
    };
    let mut html = String::from("    <div class=\"disambiguation_box\" >\n");
    let choices: Vec<_> = p.candidates.chunk_by(|a,b| a.user_id == b.user_id).collect();
    let first = &choices[0][0];
    let registered = p.user.workflow_state == "registered";
    let combine = registered && p.invitation.is_none();
    let user = html_escape(p.user.name.as_deref().unwrap_or(""));
    let path = html_escape(&p.cc.path);
    let url = link(first);
    let radio = |login: &db::MergeLogin, checked: bool, indent: usize, nested: bool, slash: &str| {
        let spaces = " ".repeat(indent);
        let checked = if checked { " checked=&quot;checked&quot;" } else { "" };
        let label = if nested {
            format!("{} ({})", html_escape(&login.account_name), html_escape(&login.unique_id))
        } else {
            friendly(login)
        };
        format!(r#"{spaces}<li>
{spaces}  <label class="radio">
{spaces}    <input type="radio" name="pseudonym_select" value="{}"{checked}{slash}>
{spaces}    {label}
{spaces}  </label>
{spaces}</li>
"#, link(login))
    };
    if choices.len() == 1 && (registered || current.is_none() || (current == Some(first.user_id) && first.matches_path)) {
        html.push_str("        <div>\n");
        let name = friendly(first);
        if combine {
            let _ = writeln!(html, "            Would you like to combine the user accounts <strong>{user}</strong> and <strong>{name}</strong>?");
        } else {
            let _ = writeln!(html, "            <p>There&#39;s a user account already associated with {path}.</p>\n\n<p><strong>Are you {name}?</strong></p>");
        }
        html.push_str("          </p>\n        </div>\n        <div class=\"button_box ic-Login-confirmation__actions\">\n          ");
        if p.registration_form {
            html.push_str(r##"<a href="#" class="btn" id="register">No</a>"##);
        }
        let _ = writeln!(html, "\n          <a href=\"{url}\" class=\"btn not_external btn-primary\" id=\"merge\">{}</a>\n        </div>", if registered { "Combine" } else { "Yes" });
        if current.is_none() && choices[0].len() > 1 {
            html.push_str(r#"          </div><!-- Close #disambiguation_box -->
          <div id="where_to_log_in" style="display:none;">
            <p><strong>Select where you would like to log in at.</strong></p>
            <ul class="unstyled_list">
"#);
            for (i, login) in choices[0].iter().enumerate() {
                html.push_str(&radio(login, i == 0, 16, true, ""));
            }
            html.push_str(r##"            </ul>
            <div class="button_box ic-Login-confirmation__actions">
              <a href="#" class="btn" id="back">Back</a>
              <a href="#" class="btn btn-primary" id="merge_if_clicked">Continue</a>
            </div>
          <!-- Purposely not closing div because it is closed below -->
"##);
        }
    } else if choices.len() == 1 && current.is_some() {
        let login = html_escape(&first.unique_id);
        let message = if let Some(invite) = &p.invitation {
            format!("The invitation for {} was sent to <strong>{path}</strong>", html_escape(&invite.course_name))
        } else {
            format!("<strong>{path}</strong> is a new account")
        };
        let _ = writeln!(html, r##"        <p>          {message}, but you are currently logged in as <strong>{login}</strong>.
        </p>
        <p><strong>Would you like to add this email address to your current account?</strong></p>
        <div class="button_box ic-Login-confirmation__actions">
          <a href="#" class="btn" id="register">No</a>
          <a href="{url}" class="btn btn-primary" id='merge'>Yes, Add Email Address</a>
        </div>"##);
    } else {
        if combine {
            let _ = writeln!(html, "          Select the account you would like to combine with <strong>{user}</strong>.");
        } else {
            let _ = writeln!(html, "          <p>There are already {} accounts associated with this email address.</p>\n\n<p>Which is you?</p>", choices.len());
        }
        html.push_str("        <ul class=\"unstyled_list\">\n");
        for (i, logins) in choices.iter().enumerate() {
            if logins.len() == 1 || Some(logins[0].user_id) == current {
                html.push_str(&radio(&logins[0], i == 0, 14, false, " /"));
            } else {
                let _ = writeln!(html, "              <li>{}\n                <ul class=\"unstyled_list\">", html_escape(&logins[0].name));
                for (j, login) in logins.iter().enumerate() {
                    html.push_str(&radio(login, i == 0 && j == 0, 20, true, " /"));
                }
                html.push_str("                </ul>\n              </li>\n");
            }
        }
        if p.registration_form {
            html.push_str(r#"            <li>
              <label class="radio">
                <input type="radio" name="pseudonym_select" value="new_user_account" />
                None of these, I&#39;m a new user
              </label>
            </li>
"#);
        }
        let _ = writeln!(html, r#"        </ul>
        <div class="button_box ic-Login-confirmation__actions">
          <a href="{url}" class="btn not_external" id="merge">Continue</a>
        </div>"#);
    }
    html.push_str("    </div>\n");
    html
}

/// `communication_channels/confirm.html.erb`: registration and account selection.
async fn confirm_page(req: Req, nonce: String, p: Pending) -> Result<Response, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let zone = crate::time_parse::account_zone_name(p.root.default_time_zone.as_deref());
    let is_default = canvas_db::accounts::special(pool, "default").await?.is_some_and(|a| a.id == p.root.id);
    let shell = if req.ctx.login.as_ref().is_some_and(|l| l.user.id != p.user.id) {
        Shell::load(&req).await?
    } else {
        Shell::load_anonymous(&req).await?
    };
    let logo = login_logo(&req.scheme)?;
    let mut action = format!("{}/register/{}", req.base_url(), nonce);
    let query = req.params.to_query(&[]);
    if !query.is_empty() {
        action.push('?');
        action.push_str(&query);
    }
    let mut merge = String::new();
    let mut style = "";
    let host = super::modules::default_host(&req.ctx).unwrap_or_else(|| req.host.clone());
    let login_url = format!("{}://{host}/login?confirm={}", req.scheme, api::params::cgi_escape(&nonce));
    let instructions = if let Some(invite) = &p.invitation {
        format!("In order to finish signing you up for the course <strong>{}</strong>, we&#39;ll need a little more information.", html_escape(&invite.course_name))
    } else {
        "In order to set up your account, we&#39;ll need a little more information.".into()
    };
    let current = req.ctx.login.as_ref();
    if let (Some(invite), Some(login)) = (&p.invitation, current)
        && p.user.workflow_state == "registered" && login.user.id != p.user.id
    {
        let hint = db::first_active_login(pool, p.user.id).await?;
        let url = format!("{}/login?enrollment={}&expected_user_id={}{}", req.base_url(),
            api::params::cgi_escape(&invite.uuid), p.user.id,
            hint.map(|v| format!("&login_hint={}", api::params::cgi_escape(&v))).unwrap_or_default());
        let invited = html_escape(p.user.name.as_deref().unwrap_or(""));
        merge = format!(r#"    <p>The invitation for {} was sent to <strong>{invited}</strong>, but you are currently logged in as <strong>{}</strong></p>
    <div class="button_box ic-Login-confirmation__actions">
      <a href="/register/{}?enrollment={}&amp;transfer_enrollment=1" class="btn" id='transfer'>Transfer Enrollment</a>
      <a href="{}" class="btn" id="login">Log in as {invited}</a>
    </div>
"#, html_escape(&invite.course_name), html_escape(login.user.name.as_deref().unwrap_or("")),
            html_escape(&nonce), html_escape(&invite.uuid), html_escape(&url));
    } else if !p.candidates.is_empty() {
        style = "display: none;";
        merge = merge_choices(&p, &nonce, &login_url, current.map(|l| l.user.id));
    } else if let Some(invite) = &p.invitation {
        style = "display: none;";
        let url = format!("{login_url}&enrollment={}", api::params::cgi_escape(&invite.uuid));
        merge = format!(r##"    <div class="disambiguation_box">
      <p>You&#39;ve been invited to join <strong>{}</strong>. To accept this request you need a Canvas account. Click the link below to create a Canvas account.</p>
      <div class="button_box ic-Login-confirmation__actions">
        <a href="{}" class="btn not_external">I Have a Canvas Account</a>
        <a href="#" class="btn" id="register">Create My Account</a>
      </div>
    </div>
"##, html_escape(&invite.course_name), html_escape(&url));
    }
    let uid_disabled = if p.unique_id.is_empty() { "" } else { "disabled=\"disabled\" " };
    let mut tz = String::from("<select name=\"user[time_zone]\" id=\"user_time_zone\">");
    let now = req.ctx.clock.now_naive();
    for value in zone_options() {
        if value.is_empty() {
            if tz.ends_with('\n') { tz.pop(); }
            tz.push_str("<option value=\"\" disabled=\"disabled\">-------------</option>\n");
        } else {
            let selected = if zone.as_deref() == Some(value) { " selected=\"selected\"" } else { "" };
            let label = crate::routes::calendar::tz::zone_label(value, now);
            tz.push_str(&format!("<option{selected} value=\"{}\">{}</option>\n", html_escape(value), html_escape(&label)));
        }
    }
    if tz.ends_with('\n') { tz.pop(); }
    tz.push_str("</select>");
    let personal = if p.personal_email {
        r#"      <div class="control-group">
        <label class="control-label" for="pseudonym_personal_email">Personal Email (optional):</label>
        <div class="controls" style="padding-top: 5px">
          <input value="" type="text" name="pseudonym[personal_email]" id="pseudonym_personal_email" />
        </div>
      </div>"#
    } else {
        ""
    };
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
    let back = if p.candidates.is_empty() { "" } else {
        "            <a href=\"#\" class=\"btn\" id=\"back\">Back</a>\n"
    };
    let form = format!(
        "    <form id=\"registration_confirmation_form\" class=\"form-horizontal bootstrap-form\" style=\"{style}\" action=\"{action}\" accept-charset=\"UTF-8\" method=\"post\"><input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" />\n      <p class=\"instructions\">{instructions}</p>\n      <input type=\"hidden\" name=\"register\" value=\"1\"/>\n      <div class=\"control-group\">\n        <label class=\"control-label\" for=\"pseudonym_unique_id\">Login:</label>\n        <div class=\"controls\" style=\"padding-top: 5px\">\n          <input {uid_disabled}type=\"text\" value=\"{uid}\" name=\"pseudonym[unique_id]\" id=\"pseudonym_unique_id\" />\n        </div>\n      </div>\n      <div class=\"control-group\">\n        <label class=\"control-label\" for=\"pseudonym_password\">\n          Password: *\n        </label>\n        <div class=\"controls\">\n          <input value=\"\" required=\"required\" type=\"password\" name=\"pseudonym[password]\" id=\"pseudonym_password\" />\n        </div>\n      </div>\n      <div class=\"control-group\">\n        <label class=\"control-label\" for=\"user_time_zone\">Time Zone:</label>\n        <div class=\"controls\">\n          {tz}\n        </div>\n      </div>\n{personal}{subscribe}      <div class=\"control-group\">\n        <div class=\"controls\">\n{terms}        </div>\n      </div>\n      <div class=\"control-group\">\n        <div class=\"controls\">\n{back}          <button type=\"submit\" class=\"btn btn-primary\">Register</button>\n        </div>\n      </div>\n</form>  \n",
        action = html_escape(&action),
        uid = html_escape(&p.unique_id),
    );
    let content = format!(
        "\n\n<div id=\"modal-box\" class=\"ic-Login-confirmation\">\n  <header class=\"ic-Login-confirmation__header\">\n    <img class=\"ic-Login-confirmation__logo\" alt=\"Canvas by Instructure\" src=\"{logo}\" />\n  </header>\n  <div class=\"ic-Login-confirmation__content\">\n  <h2 class=\"ic-Login-confirmation__headline\">Welcome Aboard!</h2>\n{merge}\n{form}  </div>\n</div>\n",
        logo = html_escape(&logo),
        form = if p.registration_form { form.as_str() } else { "" },
    );
    let mut env = Map::new();
    env.insert("PASSWORD_POLICY".into(), p.policy);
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

fn registration_response(headers: &HeaderMap, response: Response) -> Response {
    let xhr = headers.get("x-requested-with").and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    super::auth::login_redirect::cache_buster(xhr, response)
}

async fn confirm_post(State(app): State<AppState>, Path(nonce): Path<String>, req: Request) -> Response {
    let peer = crate::remote_ip::peer(&req);
    let (parts, body) = req.into_parts();
    let req = Request::from_parts(parts.clone(), body);
    api::serve_json(app, req, move |call| async move {
        let page_req = Req::from_parts(call.ctx.clone(), &parts);
        let accepts_json = crate::api::format::negotiated_accept(&parts.headers)
            .is_some_and(|a| a.starts_with("application/json"));
        match confirmation(&page_req, &nonce, &call.params, &parts, peer).await? {
            Confirmation::Failed if accepts_json => {
                let mut res = call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({})));
                let h = res.headers_mut();
                h.append(header::SET_COOKIE, fresh_csrf_cookie().1);
                Ok(registration_response(&parts.headers, res))
            }
            Confirmation::Failed => confirm_failed(&page_req).await,
            Confirmation::Redirect(res) => Ok(res),
            Confirmation::Register(p) if !p.registration_form || !call.params.has("register") => confirm_page(page_req, nonce, p).await,
            Confirmation::Register(p) => confirm_register(call, p, parts.headers, peer, accepts_json).await,
        }
    }).await
}

fn err(attr: &str, ty: &str, message: &str) -> Value {
    json!({ "attribute": attr, "message": message, "type": ty })
}

/// The `register` branch of `confirm` (the form's XHR, JSON format).
async fn confirm_register(
    call: Call,
    p: Pending,
    headers: HeaderMap,
    peer: Option<std::net::IpAddr>,
    accepts_json: bool,
) -> Result<Response, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let time_zone = call.params.value("user[time_zone]").map(|v| v.text().filter(|s| crate::time_parse::rails_zone_exists(s)));
    let subscribe = call.params.value("user[subscribe_to_emails]").map(|v| v.ar_bool());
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
    let mut ps_errors = Map::new();
    let mut uid_errors = Vec::new();
    if p.existing_login.is_none() && canvas_db::users_rows::unique_id_taken(pool, p.root.id, &unique_id).await? {
        uid_errors.push(err("unique_id", "taken", "ID already in use for this account and authentication provider"));
    }
    for (attr, msg, kind) in super::auth::pseudonyms::unique_id_errors(&unique_id) {
        uid_errors.push(err(attr, kind.unwrap_or(&msg), &msg));
    }
    if !uid_errors.is_empty() {
        ps_errors.insert("unique_id".into(), Value::Array(uid_errors));
    }
    match password {
        None => return Err(Fallback::nil_method("[]")),
        Some(pw) => {
            if let Some(codes) = super::auth::validate_password_policy(&call.ctx, &p.root, pw).await? {
                let list: Vec<Value> = codes.iter().map(|c| err("password", c, c)).collect();
                ps_errors.insert("password".into(), Value::Array(list));
            }
        }
    }
    if !user_errors.is_empty() || !ps_errors.is_empty() {
        let mut res = call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "errors": { "user": user_errors, "pseudonym": ps_errors } }),
        ));
        res.headers_mut().append(header::SET_COOKIE, fresh_csrf_cookie().1);
        return Ok(registration_response(&headers, res));
    }
    let password = password.unwrap_or_default();

    let new_cc = unique_id != p.cc.path
        && super::users::mail_address_valid(&unique_id);
    let login_email = prepare_email(&call.ctx, p.user.id, new_cc.then_some(unique_id.as_str()), false).await?;
    let personal = call.params.get("pseudonym[personal_email]").filter(|v| {
        p.personal_email && !v.trim().is_empty() && !v.eq_ignore_ascii_case(&unique_id)
    });
    let personal_email = prepare_email(&call.ctx, p.user.id, personal, true).await?;
    let preferences = if p.terms_required {
        let mut prefs = match p.user.preferences.as_deref() {
            None | Some("") => Yaml::Hash(Vec::new()),
            Some(raw) => api::raised::yaml(raw)?,
        };
        if let Yaml::Hash(entries) | Yaml::HashWithIndifferentAccess(entries) = &mut prefs {
            let value = Yaml::Time(yaml_time(now));
            if let Some((_, time)) = entries.iter_mut().find(|(k, _)| matches!(k, Yaml::Symbol(s) if s == "accepted_terms")) {
                *time = value;
            } else {
                entries.push((Yaml::Symbol("accepted_terms".into()), value));
            }
        }
        Some(yaml::encode(&prefs))
    } else {
        None
    };
    let current_id = call.ctx.login.as_ref().map_or(p.user.id, |login| login.user.id);
    let course_url = p.invitation.as_ref().map(|i| format!("{}/courses/{}", call.origin, i.course_id));
    let acceptance = plan_registration_invite(pool, p.invitation.as_ref(), call.ctx.clock.now_naive()).await?;
    let url = p.cc.confirmation_redirect.as_deref()
        .and_then(|uri| crate::ruby_uri::append_query_pair(uri, "current_user_id", &current_id.to_string()))
        .unwrap_or_else(|| format!("{}/", call.origin));
    let key = &call.ctx.app.cookie_key;
    let now_ts = call.ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers_with_expiry(key, &headers, now_ts, call.ctx.session_expire_after);
    // the HTML answer's `redirect_back_or_default(dashboard_url)`
    let return_to = match sess.get("return_to") {
        None | Some(SessionVal::Nil | SessionVal::Bool(false)) => None,
        Some(v) => match v.as_str() {
            Some(url) => Some(url),
            None if accepts_json => None,
            None => return Err(invalid_return_to(&v)),
        },
    };
    let salt = friendly_token(20);
    let persistence = random_hex(64);
    let remote_ip = crate::remote_ip::remote_ip(&headers, peer).map(|ip| ip.to_string());
    let spt_salt = random_hex(8);
    // the remember-me cookie that would carry this token is never sent (as
    // in Rails' test responses), so the stored digest is never checked
    let spt_crypted = scrypt_encrypt(&random_hex(32), &spt_salt);
    // Rails queues the association refresh before delivering the new
    // channel's confirmation. Commit both jobs with the registration.
    let sync = canvas_db::settings::get(pool, "sync_root_account_ids_on_user_records").await?
        .is_none_or(|v| v == "true");
    let refresh = if sync {
        Some(canvas_jobs::ruby::RubyOptions {
            max_attempts: 5,
            shard_id: canvas_jobs::ruby::shard_id_from_default(canvas_db::default_shard_id(pool).await?),
            ..Default::default()
        })
    } else {
        None
    };
    let mut tx = pool.begin().await?;
    if let Some(opts) = refresh {
        let job = canvas_jobs::ruby::RubyJob::PerformableMethod(super::users::merge::root_ids_job(p.user.id));
        canvas_jobs::ruby::enqueue(&mut tx, &job, &opts, now).await.map_err(Fallback::after_write)?;
    }
    let pseudonym_id = db::register_in(
        &mut tx,
        &db::Registration {
            acceptance: acceptance.as_ref(),
            existing_login: p.existing_login,
            user_id: p.user.id,
            root_id: p.root.id,
            cc_id: p.cc.id,
            time_zone,
            notifications_disabled: notifications_disabled(&p.user),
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
            login_email: login_email.as_ref(),
            personal_email: personal_email.as_ref(),
            spt_salt: &spt_salt,
            spt_crypted: &spt_crypted,
            now,
        },
    )
    .await?;
    tx.commit().await.map_err(Fallback::after_write)?;
    if let Some(plan) = &acceptance {
        finish_registration_invite(pool, plan, now).await.map_err(Fallback::after_write)?;
    }
    // `reset_session_saving_keys(:return_to)`, then the `PseudonymSession` login
    sess.reset_saving_keys(&["return_to"]);
    sess.set_str("pseudonym_credentials", &persistence);
    sess.set_i64("pseudonym_credentials_id", pseudonym_id);
    // `redirect_with_success_flash`
    let mut res = if accepts_json {
        call.json(json!({ "url": course_url.unwrap_or(url) }))
    } else {
        sess.delete("return_to");
        sess.flash_set("notice", &p.notice);
        let dest = crate::redirect::location(&call.origin, &course_url.or(return_to).unwrap_or(url));
        let res = super::modules::redirect_302(&dest, true).map_err(Fallback::after_write)?;
        page::frame_ancestors(res, &super::modules::default_host(&call.ctx).unwrap_or_default())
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

