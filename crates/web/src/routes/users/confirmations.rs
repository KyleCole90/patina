//! `POST /confirmations/:user_id/re_send(/:id)` (`communication_channels#re_send_confirmation`):
//! `CommunicationChannel#send_confirmation!` for one email or SMS channel, with the
//! Registration message its broadcast policy sends to the channel.

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_db::confirmations_store::{self as db, ConfirmChannel, ConfirmMessage, ConfirmUser};
use canvas_policy::ids::UserId;
use serde_json::json;

use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};
use crate::redirect::html_escape;
use crate::routes::auth::{Outcome, eval_policy, parse_local_id};

pub async fn re_send(State(app): State<AppState>, Path(user_id): Path<String>, req: Request) -> Response {
    let json = wants_json(&req);
    api::serve(app, req, move |call| action(call, user_id, None, json)).await
}

pub async fn re_send_id(
    State(app): State<AppState>,
    Path((user_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let json = wants_json(&req);
    api::serve(app, req, move |call| action(call, user_id, Some(id), json)).await
}

fn wants_json(req: &Request) -> bool {
    let h = |n: &str| req.headers().get(n).and_then(|v| v.to_str().ok()).unwrap_or("").to_ascii_lowercase();
    let accept = h("accept");
    accept.contains("application/json") || (h("x-requested-with") == "xmlhttprequest" && !accept.contains("text/html"))
}

async fn action(call: Call, raw_user: String, raw_id: Option<String>, json: bool) -> Outcome {
    // refusals render JSON only for a JSON request; HTML ones are pages Rails draws
    let refuse = |e: ApiError| if json { Ok(call.error(e)) } else { Err(Fallback("re_send refusal as HTML")) };
    // `ActiveRecord::RecordNotFound` outside the API: the rescue's JSON
    let not_found = || {
        ApiError::Json(
            axum::http::StatusCode::NOT_FOUND,
            json!({ "errors": { "base": "Unexpected error, ID: unknown" }, "status": "404 Not Found" }),
        )
    };
    let pool = call.ctx.app.db.default_pool();
    // `reject_student_view_student`
    if let Some(login) = &call.ctx.login
        && canvas_db::auth_rows::user_is_fake_student(pool, login.user.id).await?
    {
        return Err(Fallback("reject_student_view_student"));
    }
    // a format suffix or a non-numeric id: Rails' router and `find` decide
    let Some(user_id) = parse_local_id(&raw_user)? else {
        return Err(Fallback("re_send odd id"));
    };
    let Some(user) = db::user(pool, user_id).await? else {
        return refuse(not_found());
    };
    if call.params.get("enrollment_id").is_some() {
        return Err(Fallback("re_send enrollment invitation"));
    }
    // `render_unauthorized_action` outside the API: no WWW-Authenticate
    let Some(me) = call.ctx.login.as_ref().map(|l| l.user.id) else {
        return refuse(ApiError::Json(
            axum::http::StatusCode::UNAUTHORIZED,
            json!({ "status": "unauthenticated", "errors": [{ "message": "user authorization required" }] }),
        ));
    };
    let allowed = eval_policy(&call.ctx, &[me, user_id], &[], |p| {
        p.facts.users.get(&UserId(user_id)).is_some_and(|u| {
            p.grants(u, Some(UserId(me)), "manage") || p.grants(u, Some(UserId(me)), "manage_user_details")
        })
    })
    .await?;
    if !allowed {
        return refuse(ApiError::Unauthorized);
    }
    let cc = match raw_id.filter(|s| !s.is_empty()) {
        Some(raw) => {
            let Some(id) = parse_local_id(&raw)? else {
                return Err(Fallback("re_send odd id"));
            };
            let Some(cc) = db::channel(pool, user_id, id).await? else {
                return refuse(not_found());
            };
            cc
        }
        // `nil.send_confirmation!` raises
        None => db::default_channel(pool, user_id).await?.ok_or(Fallback("re_send without a channel"))?,
    };
    // `confirmation_limit_reached || bouncing?`: no save
    if cc.confirmation_sent_count > 2 || cc.bounce_count >= 1 {
        return Ok(call.json(json!({ "re_sent": true })));
    }
    if cc.workflow_state == "retired" {
        return Err(Fallback("re_send retired channel"));
    }
    if cc.build_pseudonym_on_confirm == Some(true) && cc.workflow_state == "active" {
        return Err(Fallback("re_send builds a pseudonym"));
    }
    if db::path_taken(pool, &cc, user_id).await? {
        return Err(Fallback("re_send path taken"));
    }
    let msg = message(&call, &user, &cc).await?;
    db::send(pool, &user, &cc, msg.as_ref(), call.ctx.clock.now_naive()).await?;
    Ok(call.json(json!({ "re_sent": true })))
}

/// The broadcast policy's dispatch for this channel, rendered; `None` when no
/// dispatch fires or Rails has no such notification.
async fn message(call: &Call, user: &ConfirmUser, cc: &ConfirmChannel) -> Result<Option<ConfirmMessage>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let path_type = if cc.path_type == "personal_email" { "email" } else { cc.path_type.as_str() };
    let unconfirmed = cc.workflow_state == "unconfirmed";
    let pending = matches!(user.workflow_state.as_str(), "pre_registered" | "creation_pending");
    let name = match path_type {
        "email" if cc.workflow_state == "active" || (unconfirmed && pending) => "Confirm Registration",
        "email" if unconfirmed && user.workflow_state == "registered" => "Confirm Email Communication Channel",
        "sms" | "slack" if unconfirmed && user.workflow_state != "creation_pending" => "Confirm SMS Communication Channel",
        _ => return Ok(None),
    };
    let Some(n) = canvas_db::notify_store::notification_by_name(pool, name).await? else {
        return Ok(None);
    };
    if name == "Confirm Registration" {
        return Err(Fallback("re_send confirm_registration message"));
    }
    if path_type == "slack" {
        return Err(Fallback("re_send slack message"));
    }
    if user.locale.is_some() {
        return Err(Fallback("re_send recipient locale"));
    }
    let root = call.ctx.domain_root_account.id;
    let settings = canvas_db::notify_store::account_settings(pool, root).await?;
    if settings.as_deref().is_some_and(|s| s.contains("outgoing_email_default_name")) {
        return Err(Fallback("re_send custom from name"));
    }
    let code = cc.confirmation_code.as_deref().ok_or(Fallback("re_send without a confirmation code"))?;
    let base = crate::notifications::base_url(&call.ctx);
    let website = base.trim_start_matches("http://").to_string();
    let common = |subject: String, body: String, html_body: Option<String>, url: Option<String>, path_type| ConfirmMessage {
        notification_id: n.id,
        notification_name: n.name.clone(),
        delay_for: n.delay_for.unwrap_or(120),
        path_type,
        subject,
        body,
        html_body,
        url,
        from_name: "Instructure Canvas".into(),
        root_account_id: root,
    };
    Ok(Some(if path_type == "email" {
        // `confirm_email_communication_channel.email.erb` and `.email.html.erb`
        let link = format!("{base}/register/{code}");
        let body = format!(
            "\nThe email address: {email} is being added to a Canvas account registered at {website}.\n\nTo prevent this address from being registered, please disregard this email.\n\nTo confirm this registration, please visit the following url:\n{link}\n",
            email = cc.path
        );
        let sentence = format!("The email address: {} is being added to a Canvas account registered at {website}.", cc.path);
        let inner = format!(
            "\n<p>\n{}\n</p>\n\nTo prevent this address from being registered, please disregard this email.\n",
            html_escape(&sentence)
        );
        let footer = format!("<a href=\"{}\">\n    Click here to confirm this registration\n  </a>", html_escape(&link));
        let html = crate::notifications::layout(&base, &inner, Some(&footer));
        common("Confirm Email: Canvas".into(), body, Some(html), Some(link), "email")
    } else {
        // `confirm_sms_communication_channel.sms.erb`; no `define_content :subject`
        let body = format!(
            "Confirm Canvas registration w/ code {code} for {user} by visiting\n{website}\n",
            user = user.name.as_deref().unwrap_or("")
        );
        common("Canvas Alert".into(), body, None, None, "sms")
    }))
}
