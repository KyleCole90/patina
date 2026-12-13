//! `POST /confirmations/:user_id/re_send(/:id)` (`communication_channels#re_send_confirmation`):
//! `CommunicationChannel#send_confirmation!` for one email or SMS channel, with the
//! Registration message its broadcast policy sends to the channel.

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_db::confirmations_store::{self as db, ConfirmChannel, ConfirmMessage, ConfirmUser};
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::json;

use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};
use crate::redirect::html_escape;
use crate::routes::auth::{Outcome, eval_policy};

pub async fn re_send(State(app): State<AppState>, Path(user_id): Path<String>, req: Request) -> Response {
    let json = wants_json(&req);
    let xhr = crate::page::error_pages::is_xhr(req.headers());
    api::serve(app, req, move |call| action(call, user_id, None, json, xhr)).await
}

pub async fn re_send_id(
    State(app): State<AppState>,
    Path((user_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let json = wants_json(&req);
    let xhr = crate::page::error_pages::is_xhr(req.headers());
    api::serve(app, req, move |call| action(call, user_id, Some(id), json, xhr)).await
}

fn wants_json(req: &Request) -> bool {
    let h = |n: &str| req.headers().get(n).and_then(|v| v.to_str().ok()).unwrap_or("").to_ascii_lowercase();
    req.uri().path().ends_with(".json") || (h("x-requested-with") == "xmlhttprequest" && !h("accept").contains("text/html"))
}

async fn action(call: Call, raw_user: String, raw_id: Option<String>, json: bool, xhr: bool) -> Outcome {
    let sent = || crate::routes::auth::login_redirect::cache_buster(xhr, call.json(json!({ "re_sent": true })));
    // refusals render JSON for a JSON request; HTML uses Rails' standard error pages
    let refuse = |e: ApiError, html_fb: Fallback| if json { Ok(call.error(e)) } else { Err(html_fb) };
    // `ActiveRecord::RecordNotFound` outside the API: the rescue's JSON
    let not_found = || {
        ApiError::Json(
            axum::http::StatusCode::NOT_FOUND,
            json!({ "errors": { "base": "Unexpected error, ID: unknown" }, "status": "404 Not Found" }),
        )
    };
    let unauth_at = || {
        Fallback::unauthorized_at(crate::page::error_pages::ErrorAt {
            no_context: true,
            ..Default::default()
        })
    };
    let pool = call.ctx.app.db.default_pool();
    // `reject_student_view_student`
    if let Some(login) = &call.ctx.login
        && canvas_db::auth_rows::user_is_fake_student(pool, login.user.id).await?
    {
        return denied(&call, json, unauth_at()).await;
    }
    let Some(user_id) = crate::api::find::find_id(&raw_user)? else {
        return refuse(not_found(), Fallback::NOT_FOUND);
    };
    let Some(user) = db::user(pool, user_id).await? else {
        return refuse(not_found(), Fallback::NOT_FOUND);
    };
    if let Some(raw) = call.params.get("enrollment_id") {
        let Some(id) = crate::api::find::find_id(raw)? else {
            return refuse(not_found(), Fallback::NOT_FOUND);
        };
        let Some(e) = db::invitation(pool, id, user_id).await? else {
            return refuse(not_found(), Fallback::NOT_FOUND);
        };
        let Some(me) = call.ctx.login.as_ref().map(|l| l.user.id) else {
            return denied(&call, json, Fallback::LOGIN_REQUIRED).await;
        };
        if !may_invite(&call, me, &e).await? {
            return denied(&call, json, unauth_at()).await;
        }
        let resend = matches!(e.state.as_str(), "invited" | "active");
        if resend || user.workflow_state == "registered" {
            let mut res = sent();
            super::profile_api::sync_fresh_session(&call, &mut res).await?;
            if resend {
                send_invitation(&call, &user, &e).await?;
            }
            return Ok(res);
        }
        // An unavailable enrollment for an unregistered user resends
        // the channel confirmation after the course permission check.
    } else {
        // `render_unauthorized_action` outside the API: no WWW-Authenticate
        let Some(me) = call.ctx.login.as_ref().map(|l| l.user.id) else {
            return denied(&call, json, Fallback::LOGIN_REQUIRED).await;
        };
        let allowed = eval_policy(&call.ctx, &[me, user_id], &[], |p| {
            p.facts.users.get(&UserId(user_id)).is_some_and(|u| {
                p.grants(u, Some(UserId(me)), "manage") || p.grants(u, Some(UserId(me)), "manage_user_details")
            })
        })
        .await?;
        if !allowed {
            return denied(&call, json, unauth_at()).await;
        }
    }
    let mut cc = match raw_id.filter(|s| !s.is_empty()) {
        Some(raw) => {
            let Some(id) = crate::api::find::find_id(&raw)? else {
                return refuse(not_found(), Fallback::NOT_FOUND);
            };
            let Some(cc) = db::channel(pool, user_id, id).await? else {
                return refuse(not_found(), Fallback::NOT_FOUND);
            };
            cc
        }
        // `nil.send_confirmation!` raises
        None => db::default_channel(pool, user_id).await?.ok_or_else(|| Fallback::nil_method("send_confirmation!"))?,
    };
    // `confirmation_limit_reached || bouncing?`: no save
    if cc.confirmation_sent_count > 2 || cc.bounce_count >= 1 {
        let mut res = sent();
        super::profile_api::sync_fresh_session(&call, &mut res).await?;
        return Ok(res);
    }
    if cc.workflow_state == "retired" {
        if cc.path_type == "sms" && user.otp_communication_channel_id == Some(cc.id) {
            return Err(Fallback::RECORD_INVALID);
        }
    } else if db::path_taken(pool, &cc, user_id).await? {
        return Err(Fallback::RECORD_INVALID);
    }
    if cc.confirmation_code.is_none() {
        let length = if matches!(cc.path_type.as_str(), "email" | "personal_email") { 25 } else { 4 };
        cc.confirmation_code = Some(crate::routes::auth::crypto::canvas_slug(None, length));
    }
    let msg = message(&call.ctx, &user, &cc).await?;
    // CommunicationChannel#consider_building_pseudonym copies the
    // first active login's credentials, or generates an initial password.
    let now = call.ctx.clock.now_naive();
    let (normalized, crypted, salt, persistence, single_access, perishable);
    let login = if cc.build_pseudonym_on_confirm == Some(true) && cc.workflow_state == "active" {
        use crate::routes::auth::crypto::{authlogic_hex_token, friendly_token, normalize_unique_id_ascii, scrypt_encrypt};
        use canvas_db::auth_rows as auth;
        let account = canvas_db::accounts::special(pool, "default").await?.ok_or(Fallback::NOT_FOUND)?;
        normalized = normalize_unique_id_ascii(&cc.path).unwrap_or_else(|| cc.path.to_lowercase());
        if normalized.is_empty() || cc.path.chars().count() > 100
            || auth::exists_pseudonym_unique_id(pool, account.id, &normalized, None, true, None).await?
        {
            return Err(Fallback::RECORD_INVALID);
        }
        let old = auth::list_pseudonyms_for_user(pool, user.id).await?.into_iter()
            .find(|p| p.account_id == account.id && p.workflow_state == "active");
        let generated = old.is_none();
        if let Some(p) = old {
            salt = p.password_salt;
            crypted = p.crypted_password;
        } else {
            salt = friendly_token(20);
            crypted = scrypt_encrypt(&friendly_token(20), &salt);
        }
        persistence = authlogic_hex_token();
        single_access = friendly_token(20);
        perishable = friendly_token(20);
        Some(auth::NewPseudonym {
            user_id: user.id,
            account_id: account.id,
            workflow_state: "active",
            unique_id: &cc.path,
            unique_id_normalized: &normalized,
            crypted_password: &crypted,
            password_salt: &salt,
            persistence_token: &persistence,
            single_access_token: &single_access,
            perishable_token: &perishable,
            password_auto_generated: generated.then_some(true),
            sis_user_id: None,
            integration_id: None,
            authentication_provider_id: None,
            declared_user_type: None,
            now,
        })
    } else {
        None
    };
    let gained = db::send(pool, &user, &cc, msg.as_ref(), login.as_ref(), now).await?;
    super::sync_new_roots(&call, user.id, usize::from(gained)).await?;
    let mut res = sent();
    super::profile_api::sync_fresh_session(&call, &mut res)
        .await
        .map_err(Fallback::after_write)?;
    Ok(res)
}

async fn denied(call: &Call, json: bool, html_error: Fallback) -> Outcome {
    if !json {
        return Err(html_error);
    }
    let mut res = super::unauthorized(call);
    res.headers_mut().remove(axum::http::header::WWW_AUTHENTICATE);
    if call.ctx.login.is_none() && call.ctx.session_cookie.is_none() {
        if let Some(rc) = &call.ctx.request_context {
            rc.forget_session_id();
        }
    } else {
        super::profile_api::sync_fresh_session(call, &mut res).await?;
    }
    let locale = api::locale::infer(&call.ctx, api::locale::Context::None).await?;
    api::locale::localized(res, Some(&locale)).await
}

/// The broadcast policy's dispatch for this channel, rendered; `None` when no
/// dispatch fires or Rails has no such notification.
pub(crate) async fn message(ctx: &crate::Ctx, user: &ConfirmUser, cc: &ConfirmChannel) -> Result<Option<ConfirmMessage>, Fallback> {
    let path_type = if cc.path_type == "personal_email" { "email" } else { cc.path_type.as_str() };
    let unconfirmed = cc.workflow_state == "unconfirmed";
    let pending = matches!(user.workflow_state.as_str(), "pre_registered" | "creation_pending");
    let name = match path_type {
        "email" if cc.workflow_state == "active" || (unconfirmed && pending) => "Confirm Registration",
        "email" if unconfirmed && user.workflow_state == "registered" => "Confirm Email Communication Channel",
        "sms" | "slack" if unconfirmed && user.workflow_state != "creation_pending" => "Confirm SMS Communication Channel",
        _ => return Ok(None),
    };
    render_message(ctx, user, cc, name, ctx.domain_root_account.id).await
}

/// Users::CreationNotifyPolicy targets the new user's channel directly.
/// Registration messages belong to the login. Merge notices belong to the channel.
pub(super) async fn notify_created(
    call: &Call,
    user_id: i64,
    channel_id: i64,
    login_id: i64,
    account: i64,
    name: &str,
) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let user = db::user(pool, user_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let cc = db::channel(pool, user_id, channel_id).await?.ok_or(Fallback::NOT_FOUND)?;
    if let Some(msg) = render_message(&call.ctx, &user, &cc, name, account).await? {
        let login = (name != "Merge Email Communication Channel").then_some(login_id);
        let mut tx = pool.begin().await?;
        msg.stage(&mut tx, user_id, &cc, login, call.ctx.clock.now_naive()).await?;
        tx.commit().await?;
    }
    Ok(())
}

async fn render_message(
    ctx: &crate::Ctx,
    user: &ConfirmUser,
    cc: &ConfirmChannel,
    name: &str,
    root: i64,
) -> Result<Option<ConfirmMessage>, Fallback> {
    let pool = ctx.app.db.default_pool();
    let path_type = if cc.path_type == "personal_email" { "email" } else { cc.path_type.as_str() };
    let Some(n) = canvas_db::notify_store::notification_by_name(pool, name).await? else {
        return Ok(None);
    };
    let locale = user.locale.as_deref().filter(|l| !l.is_empty()).unwrap_or("en");
    let t = |key: &str, default: &str, vars: &[(&str, &str)]| {
        crate::i18n::t(locale, &format!("messages.{key}"), default, vars)
    };
    let settings = canvas_db::notify_store::account_settings(pool, root).await?;
    let from_name = Settings::parse(settings.as_deref())
        .str("outgoing_email_default_name")
        .filter(|s| !s.is_empty())
        .unwrap_or("Instructure Canvas")
        .to_string();
    let code = cc.confirmation_code.as_deref().unwrap_or_default();
    let base = crate::notifications::base_url(ctx);
    let website = base.trim_start_matches("http://").to_string();
    let common = |subject: String, body: String, html_body: Option<String>, url: Option<String>, path_type| ConfirmMessage {
        notification: n.clone(),
        path_type,
        rendered: canvas_db::notify_store::Rendered {
            subject,
            body,
            html_body: html_body.unwrap_or_default(),
            url,
            from_name: Some(from_name.clone()),
            reply_to_name: None,
        },
        root_account_id: root,
    };
    Ok(Some(if name == "Merge Email Communication Channel" {
        let link = format!("{base}/register/{code}");
        let vars = [("host", website.as_str())];
        let subject = t("merge_email_communication_channel.email.subject", "New Canvas Account", &[]);
        let text = "An account has been created for you at %{host}, but you already have a Canvas account.";
        let sentence = t("merge_email_communication_channel.email.body",
            &format!("{text}  If you would like to merge them together, please visit the following url:\n"), &vars);
        let paragraph = t("merge_email_communication_channel.email.html.account_created", text, &vars);
        let merge = crate::i18n::t_wrapped(
            locale, "messages.merge_email_communication_channel.email.html.merge2",
            "If you would like to merge them together, *click here*", &[],
            &[&format!(r#"<a href="{}">\1</a>"#, html_escape(&link))],
        );
        let inner = format!("<p>{}</p>\n<p>{merge}</p>\n", html_escape(&paragraph));
        let html = crate::notifications::layout_loc(&base, locale, &inner, None);
        common(subject, format!("{sentence}{link}\n"), Some(html), Some(link), "email")
    } else if matches!(name, "Pseudonym Registration" | "Pseudonym Registration Done") {
        let done = name == "Pseudonym Registration Done";
        let key = if done { "pseudonym_registration_done" } else { "pseudonym_registration" };
        let account = canvas_db::accounts_rows::find_account(pool, root).await?.ok_or(Fallback::NOT_FOUND)?;
        let account = account.name.as_deref().unwrap_or_default();
        let vars = [("account", account)];
        let link = if done { format!("{base}/profile") } else { format!("{base}/register/{code}") };
        let text = if done { "You have been registered for a Canvas account at %{account}!  " } else {
            "You have been registered for a Canvas account at %{account}!  Before you can log in and start using Canvas, you'll need to finish the configuration process."
        };
        if matches!(path_type, "sms" | "slack") {
            let first = t(&format!("{key}.sms.body"), text, &vars);
            let last = if done { "Visit the following url to access your account %{link}" }
                else { "Click the following url to finish the registration process: %{link}" };
            let last = t(&format!("{key}.sms.link"), last, &[("link", &link)]);
            let subject = crate::i18n::t(locale, "message.default_subject", "Canvas Alert", &[]);
            common(subject, format!("\n{first}\n\n{last}\n"), None, Some(link), if path_type == "slack" { "slack" } else { "sms" })
        } else {
            let subject = if done { "Canvas Registration Complete" } else { "Finish Registration: Canvas" };
            let subject = t(&format!("{key}.email.subject"), subject, &[]);
            let details = if done { "Visit the following url to access your account:" }
                else { "To finish the registration process, please visit the following url:" };
            let details = t(&format!("{key}.email.link_message"), details, &[]);
            let sentence = t(&format!("{key}.email.body"), text, &vars);
            let label = if done { "Click here to access your account" } else { "Click here to finish the registration process" };
            let label = t(&format!("{key}.email.html.link"), label, &[]);
            let paragraph = t(&format!("{key}.email.html.body"), text.trim_end(), &vars);
            let anchor = format!("<a href=\"{}\">\n  {}\n</a>", html_escape(&link), html_escape(&label));
            let paragraph = format!("<p>{}</p>", html_escape(&paragraph));
            let inner = if done { format!("\n{paragraph}\n\n{anchor}\n") } else { format!("\n{anchor}\n\n{paragraph}\n") };
            let html = crate::notifications::layout_with_profile(&base, locale, &inner, None, done);
            let prefix = if done { "\n" } else { "\n\n" };
            common(subject, format!("{prefix}{sentence}\n\n{details}\n{link}\n"), Some(html), Some(link), "email")
        }
    } else if name == "Confirm Registration" {
        let account = db::registration_settings(pool, user.id, &cc.path).await?;
        let settings = Settings::parse(account.as_deref());
        let product = settings.str("product_name").map(str::to_string)
            .unwrap_or_else(|| crate::i18n::t(locale, "product_name", "Canvas", &[]));
        let short_name = user.short_name.as_deref().or(user.name.as_deref()).unwrap_or("");
        let vars = [("product_name", product.as_str()), ("user", short_name), ("website", website.as_str())];
        let link = format!("{base}/register/{code}");
        let subject = t("confirm_registration.email.subject", "Confirm Registration: %{product_name}", &vars);
        let text = "Thank you for registering with %{product_name}!  This email is confirmation that the user %{user} is registering for a new account at %{website}.";
        let sentence = t("confirm_registration.email.body", text, &vars);
        let details = t("confirm_registration.email.details", "To finish the registration process, please visit the following url:", &[]);
        let body = format!("\n{sentence}\n\n{details}\n{link}\n");
        let label = t("confirm_registration.email.html.link", "Click here to finish the registration process", &[]);
        let paragraph = t("confirm_registration.email.html.body", text, &vars);
        let inner = format!(
            "\n<a href=\"{}\">\n  {}\n</a>\n\n<p>{}</p>\n",
            html_escape(&link), html_escape(&label), html_escape(&paragraph),
        );
        let html = crate::notifications::layout_loc(&base, locale, &inner, None);
        common(subject, body, Some(html), Some(link), "email")
    } else if path_type == "email" {
        let link = format!("{base}/register/{code}");
        let vars = [("email", cc.path.as_str()), ("website", website.as_str())];
        let text = "The email address: %{email} is being added to a Canvas account registered at %{website}.";
        let reject = "To prevent this address from being registered, please disregard this email.";
        let sentence = t("confirm_email_communication_channel.email.body", &format!("{text}\n\n{reject}"), &vars);
        let details = t("confirm_email_communication_channel.email.details", "To confirm this registration, please visit the following url:", &[]);
        let body = format!("\n{sentence}\n\n{details}\n{link}\n");
        let sentence = t("confirm_email_communication_channel.email.html.body", text, &vars);
        let reject = t("confirm_email_communication_channel.email.html.reject_message", reject, &[]);
        let inner = format!("\n<p>\n{}\n</p>\n\n{}\n", html_escape(&sentence), html_escape(&reject));
        let label = t("confirm_email_communication_channel.email.html.details", "Click here to confirm this registration", &[]);
        let footer = format!("<a href=\"{}\">\n    {}\n  </a>", html_escape(&link), html_escape(&label));
        let html = crate::notifications::layout_loc(&base, locale, &inner, Some(&footer));
        let subject = t("confirm_email_communication_channel.email.subject", "Confirm Email: Canvas", &[]);
        common(subject, body, Some(html), Some(link), "email")
    } else {
        // Message#parse! falls back to the SMS template for Slack.
        let text = t(
            "confirm_sms_communication_channel.sms.body",
            "Confirm Canvas registration w/ code %{confirmation_code} for %{user} by visiting\n%{website}",
            &[("confirmation_code", code), ("user", user.name.as_deref().unwrap_or("")), ("website", &website)],
        );
        let subject = crate::i18n::t(locale, "message.default_subject", "Canvas Alert", &[]);
        common(subject, format!("{text}\n"), None, None, if path_type == "slack" { "slack" } else { "sms" })
    }))
}

/// User#can_create_enrollment_for?
async fn may_invite(call: &Call, me: i64, e: &db::Invitation) -> Result<bool, Fallback> {
    if e.template == Some(true) || (matches!(e.kind.as_str(), "StudentEnrollment" | "ObserverEnrollment")
        && canvas_db::enrollments_store::is_master_course(call.ctx.app.db.default_pool(), e.course_id).await?)
    {
        return Ok(false);
    }
    let right = match e.kind.as_str() {
        "TeacherEnrollment" => "add_teacher_to_course",
        "TaEnrollment" => "add_ta_to_course",
        "DesignerEnrollment" => "add_designer_to_course",
        "StudentEnrollment" => "add_student_to_course",
        "ObserverEnrollment" => "add_observer_to_course",
        _ => return Ok(false),
    };
    let scope = canvas_policy::enrollment_facts::GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(e.course_id)],
        accounts: vec![AccountId(e.root)],
        ..Default::default()
    };
    super::Perm::load(call, &scope).await?
        .ask(|p| p.grants(&p.facts.courses[&CourseId(e.course_id)], Some(UserId(me)), right))
        .await
}

/// Enrollment#re_send_confirmation! dispatches to a registered user
/// through notification policies, or directly to the registration channel.
async fn send_invitation(call: &Call, user: &ConfirmUser, e: &db::Invitation) -> Result<(), Fallback> {
    use canvas_db::notify_store as ns;
    let pool = call.ctx.app.db.default_pool();
    let registered = user.workflow_state == "registered";
    if e.self_enrolled == Some(true) || (registered && e.kind == "ObserverEnrollment") {
        return Ok(());
    }
    let name = if registered { "Enrollment Invitation" } else { "Enrollment Registration" };
    let Some(n) = ns::notification_by_name(pool, name).await? else {
        return Ok(());
    };
    let plan = if registered {
        ns::plan_full(pool, &n, &[user.id], false, false, true, true).await?.map_err(Fallback)?
    } else {
        let Some(cc) = db::default_channel(pool, user.id).await? else {
            return Ok(());
        };
        ns::Plan {
            deliveries: vec![ns::Delivery { user_id: user.id, channel_id: cc.id, to: cc.path }],
            ..Default::default()
        }
    };
    let email = ns::user_primary_email(pool, user.id).await?.unwrap_or_default();
    let settings = ns::account_settings(pool, e.root).await?;
    let settings = Settings::parse(settings.as_deref());
    let from_name = settings.str("outgoing_email_default_name").filter(|s| !s.is_empty()).unwrap_or("Instructure Canvas");
    let base = crate::notifications::base_url(&call.ctx);
    let from_name = if registered { e.course.as_str() } else { from_name };
    let message = invitation_message(&base, e, user, &email, from_name, n.category.as_deref() == Some("Registration"));
    let rendered = vec![message; plan.deliveries.len()];
    ns::write(pool, &n, &plan, "Enrollment", e.id, Some(e.root), &rendered, call.ctx.clock.now_naive()).await?;
    Ok(())
}

/// The enrollment invitation and registration templates share the
/// course link and login table. Registration omits the settings link.
fn invitation_message(
    base: &str,
    e: &db::Invitation,
    user: &ConfirmUser,
    email: &str,
    from_name: &str,
    registration: bool,
) -> canvas_db::notify_store::Rendered {
    let locale = user.locale.as_deref().filter(|s| !s.is_empty()).unwrap_or("en");
    let registered = user.workflow_state == "registered";
    let template = if registered { "enrollment_invitation" } else { "enrollment_registration" };
    let role = e.role.clone().unwrap_or_else(|| super::profile_settings::readable_enrollment_type(locale, &e.kind));
    let vars = [("course", e.course.as_str()), ("role_type", &role), ("account", &e.account)];
    let t = |key: &str, default: &str| {
        crate::i18n::t(locale, &format!("messages.{template}.email.{key}"), default, &vars)
    };
    let link = format!("{base}/courses/{}?invitation={}", e.course_id, e.uuid.as_deref().unwrap_or_default());
    let invitation = if registered {
        "You've been invited to participate in the course, %{course}. Course role: %{role_type}"
    } else {
        "You've been invited to participate in a class at %{account}.  The class is called %{course}. Course role: %{role_type}"
    };
    let sentence = crate::i18n::t_inferred(locale, invitation, &vars);
    let para = if registered { sentence.clone() } else { t("html.body", invitation) };
    let details = t("details", if registered {
        "Visit the course page here:"
    } else {
        "You'll need to register with Canvas before you can participate in the class.  To get started, visit the course page here:"
    });
    let name = user.name.as_deref().unwrap_or_default();
    let login = e.login.clone().unwrap_or_else(|| t("none", "none"));
    let label = |key: &str, default: &str| crate::i18n::before_label(locale, &t(&format!("html.{key}"), default));
    let mut body = format!("\n{sentence}\n\n{} {name}\n{} {email}\n", label("name", "Name"), label("email", "Email"));
    if email != login {
        body.push_str(&format!("{} {login}", label("username", "Username")));
    }
    body.push_str(&format!("\n\n{details}\n{link}\n"));
    if !registration {
        body = crate::notifications::with_footer_loc(base, locale, &body);
    }
    let mut inner = format!(
        r###"

<p>
  {}
</p>

<table border="0" style="font-size: 14px; color: #444444;
    font-family: 'Open Sans', 'Lucida Grande', 'Segoe UI', Arial, Verdana, 'Lucida Sans Unicode', Tahoma, 'Sans Serif';
    border-collapse: collapse;">
    <tr>
        <td style="padding-right: 10px;">{}:</td>
        <td style="font-weight: bold;">{}</td>
    </tr>
    <tr>
        <td style="padding-right: 10px">{}:</td>
        <td style="font-weight: bold;">{}</td>
    </tr>
"###,
        html_escape(&para), html_escape(&t("html.name", "Name")), html_escape(name),
        html_escape(&t("html.email", "Email")), html_escape(email),
    );
    if login != email {
        inner.push_str(&format!(
            r#"      <tr>
          <td style="padding-right: 10px;">{}:</td>
          <td style="font-weight: bold;">{}</td>
      </tr>
"#,
            html_escape(&t("html.username", "Username")), html_escape(&login),
        ));
    }
    if !registered {
        inner.insert(0, '\n');
    }
    inner.push_str("</table>\n\n");
    if !registered {
        let details = t("html.details", "You'll need to register with Canvas before you can participate in the class.");
        inner.push_str(&format!("<p>{}</p>\n\n", html_escape(&details)));
    }
    inner.push_str(&format!(
        r###"<br><br>

<table width="100%" border="0" style="text-align:center;">
  <tr>
    <td>
      <a href="{}" style="color: #FFFFFF; background-color: #2B7ABC; padding: 8px 40px; border-radius: 3px; text-decoration: none; font-weight: bold;">
        {}
      </a>
    </td>
  </tr>
</table>
"###,
        html_escape(&link), html_escape(&crate::i18n::t_inferred(locale, "Get Started", &[])),
    ));
    let footer = registered.then(|| format!(
        "<a href=\"{}\">\n    {}\n  </a>", html_escape(&link), html_escape(&t("html.link", "Click here to view the course page")),
    ));
    canvas_db::notify_store::Rendered {
        subject: t("subject", "Course Invitation"),
        body,
        html_body: crate::notifications::layout_with_profile(base, locale, &inner, footer.as_deref(), registered),
        url: Some(link),
        from_name: Some(from_name.to_string()),
        reply_to_name: None,
    }
}
