//! `POST /confirmations/:user_id/re_send(/:id)` (`communication_channels#re_send_confirmation`):
//! `CommunicationChannel#send_confirmation!` for one email or SMS channel, with the
//! Registration message its broadcast policy sends to the channel.

pub use canvas_web_core::routes::users::confirmations::*;
use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_db::confirmations_store as db;
use canvas_db::confirmations_store::ConfirmUser;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::json;

use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};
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
    let built = if cc.build_pseudonym_on_confirm == Some(true) && cc.workflow_state == "active" {
        Some(crate::routes::auth::pseudonyms::ChannelLogin::build(pool, user.id, &cc.path).await?)
    } else {
        None
    };
    let login = built.as_ref().map(|b| b.new_pseudonym(now));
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
    use crate::notifications_enrollment::{EnrollmentBroadcast, EnrollmentSave};
    let save = EnrollmentSave {
        user_id: user.id,
        user_registered: user.workflow_state == "registered",
        kind: &e.kind,
        self_enrolled: e.self_enrolled == Some(true),
        course_id: e.course_id,
        course_created: false,
        root_account_id: e.root,
        section_id: 0,
        new_record: false,
        was: Some(&e.state),
        state: &e.state,
        effective: &e.state,
        re_send: true,
    };
    let mut broadcast = EnrollmentBroadcast::default();
    broadcast.plan(&call.ctx, &save).await?;
    broadcast.send(&call.ctx, e.id).await
}
