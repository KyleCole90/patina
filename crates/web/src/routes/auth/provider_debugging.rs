//! `authentication_providers#start_debugging`, `#debug_data` and
//! `#stop_debugging`: a provider's login-debugging state, kept in Redis
//! under `auth_provider_debugging/<global id>/<key>` for 30 minutes.

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::auth_rows as db;
use canvas_policy::ids::{AccountId, UserId};
use serde_json::json;

use super::redis_client::RedisClient;
use super::{Outcome, resolve_account};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};
use crate::page::error_pages::ErrorAt;

const DEBUG_EXPIRE_SECS: i64 = 30 * 60;

/// `debugging_sections` and `debugging_keys` per provider class.
fn sections(auth_type: &str) -> Option<&'static [(Option<&'static str>, &'static [(&'static str, &'static str)])]> {
    const CAS: &[(Option<&str>, &[(&str, &str)])] = &[(
        None,
        &[("debugging", "Testing state"), ("ticket_received", "Received CAS Ticket"), ("validate_service_ticket", "Validated Service Ticket")],
    )];
    const OIDC: &[(Option<&str>, &[(&str, &str)])] = &[(
        None,
        &[
            ("debugging", "Testing state"),
            ("nonce", "Nonce"),
            ("authorize_url", "Authorize URL"),
            ("get_token_response", "Error fetching access token"),
            ("claims_response", "Error fetching user details"),
            ("id_token", "ID Token"),
            ("header", "Header"),
            ("claims", "Claims"),
            ("userinfo", "Userinfo"),
            ("validation_error", "Validation error"),
        ],
    )];
    const SAML: &[(Option<&str>, &[(&str, &str)])] = &[
        (None, &[("debugging", "Testing state")]),
        (
            Some("AuthnRequest sent to IdP"),
            &[("request_id", "Request ID"), ("to_idp_url", "LoginRequest encoded URL"), ("to_idp_xml", "LoginRequest XML sent to IdP")],
        ),
        (
            Some("AuthnResponse from IdP"),
            &[
                ("idp_in_response_to", "IdP InResponseTo"),
                ("idp_login_destination", "IdP LoginResponse destination"),
                ("is_valid_login_response", "Canvas thinks response is valid"),
                ("login_response_validation_error", "Validation Error"),
                ("login_to_canvas_success", "User succesfully logged into Canvas"),
                ("canvas_login_fail_message", "Canvas Login failure message"),
                ("logged_in_user_id", "Logged in user id"),
                ("idp_response_encoded", "IdP LoginResponse encoded"),
                ("idp_response_xml_encrypted", "IdP LoginResponse encrypted"),
                ("idp_response_xml_decrypted", "IdP LoginResponse Decrypted"),
            ],
        ),
        (
            Some("LogoutRequest sent to IdP"),
            &[("logout_request_id", "Logout request id"), ("logout_to_idp_url", "LogoutRequest encoded URL"), ("logout_to_idp_xml", "LogoutRequest XML sent to IdP")],
        ),
        (
            Some("LogoutResponse from IdP"),
            &[
                ("idp_logout_in_response_to", "IdP Logout InResponseTo"),
                ("idp_logout_destination", "IdP LogoutResponse Destination"),
                ("idp_logout_response_encoded", "IdP LogoutResponse encoded"),
                ("idp_logout_response_xml_encrypted", "IdP LogoutResponse XML"),
            ],
        ),
    ];
    match auth_type {
        "cas" => Some(CAS),
        "openid_connect" => Some(OIDC),
        "saml" => Some(SAML),
        _ => None,
    }
}

#[derive(Clone, Copy)]
enum Action {
    Start,
    Show,
    Stop,
}

pub async fn start(State(app): State<AppState>, Path((a, id)): Path<(String, String)>, req: Request) -> Response {
    serve(app, req, a, id, Action::Start).await
}

pub async fn show(State(app): State<AppState>, Path((a, id)): Path<(String, String)>, req: Request) -> Response {
    serve(app, req, a, id, Action::Show).await
}

pub async fn stop(State(app): State<AppState>, Path((a, id)): Path<(String, String)>, req: Request) -> Response {
    serve(app, req, a, id, Action::Stop).await
}

/// jQuery sends PUT and DELETE as POST with `_method`.
pub async fn method_override(State(app): State<AppState>, Path((a, id)): Path<(String, String)>, req: Request) -> Response {
    let json_format = crate::routes::inbox::wants_json(&req) && crate::routes::inbox::is_xhr(&req);
    api::serve_json(app, req, move |call| async move {
        let action = match call.params.get("_method").map(str::to_ascii_lowercase).as_deref() {
            Some("put" | "patch") => Action::Start,
            Some("delete") => Action::Stop,
            _ => return Err(Fallback::method_override_or_no_route(call.params.get("_method"))),
        };
        run(call, a, id, action, json_format).await
    })
    .await
}

async fn serve(app: AppState, req: Request, account: String, id: String, action: Action) -> Response {
    let json_format = crate::routes::inbox::wants_json(&req) && crate::routes::inbox::is_xhr(&req);
    api::serve_json(app, req, move |call| run(call, account, id, action, json_format)).await
}

fn key(id: i64, name: &str) -> String {
    format!("auth_provider_debugging/{id}/{name}")
}

async fn run(call: Call, account_raw: String, id_raw: String, action: Action, json_format: bool) -> Outcome {
    let Some(account) = resolve_account(&call.ctx, &account_raw).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    // `require_root_account_management`
    if account.parent_account_id.is_some() {
        return Err(Fallback("debugging on a sub-account"));
    }
    let user_id = call.ctx.login.as_ref().map(|l| l.user.id).ok_or(Fallback::LOGIN_REQUIRED)?;
    let granted = super::eval_policy(&call.ctx, &[user_id], &[account.id], |p| {
        p.grants(p.account(AccountId(account.id)), Some(UserId(user_id)), "manage_account_settings")
    })
    .await?;
    if !granted {
        if !json_format {
            return Err(Fallback::unauthorized_at(ErrorAt::new("Account", account.id, None)));
        }
        return Ok(call.error(ApiError::Json(
            StatusCode::FORBIDDEN,
            json!({ "status": "unauthorized", "errors": [{ "message": "user not authorized to perform that action" }] }),
        )));
    }
    let pool = call.ctx.app.db.default_pool();
    // `authentication_providers.active.find(params[:authentication_provider_id])`
    let not_found = || Fallback::not_found_at(ErrorAt::new("Account", account.id, None));
    let Some(id) = crate::api::find::find_id(&id_raw)? else {
        return Err(not_found());
    };
    let Some(ap) = db::find_active_auth_provider_by_id(pool, account.id, id).await.map_err(crate::api::raised::db_err)? else {
        return Err(not_found());
    };
    if canvas_db::default_shard_id(pool).await? != 0 {
        return Err(Fallback("debugging on a sharded provider id"));
    }
    // OpenID Connect subclasses inherit debugging; only the base classes are mapped
    let auth_type = ap.auth_type.clone().unwrap_or_default();
    let Some(secs) = sections(&auth_type) else {
        return Err(Fallback("debugging an unmapped provider type"));
    };
    // `debug_get` passes `failsafe: nil`; `stop_debugging`'s DEL and
    // `debug_set`'s SET don't, so Rails raises on those
    let mut redis = match (RedisClient::connect(call.ctx.app.test_mode), &action) {
        (Ok(r), _) => r,
        (Err(_), Action::Show) => {
            return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({ "errors": ["Provider is not currently debugging"] }))));
        }
        (Err(_), _) => return Err(crate::routes::auth::redis_client::unreachable(call.ctx.app.test_mode)),
    };
    let test_mode = call.ctx.app.test_mode;
    let clear = |redis: &mut RedisClient| -> Result<(), Fallback> {
        for (_, keys) in secs {
            for (k, _) in *keys {
                redis.del(&key(ap.id, k)).map_err(|e| e.raised(test_mode))?;
            }
        }
        Ok(())
    };
    match action {
        Action::Stop => {
            clear(&mut redis)?;
            Ok(call.json(json!({ "status": "ok" })))
        }
        Action::Start => {
            clear(&mut redis)?;
            redis
                .set_ex(&key(ap.id, "debugging"), DEBUG_EXPIRE_SECS, "Waiting for attempted login")
                .map_err(|e| e.raised(test_mode))?;
            render(&call, &mut redis, ap.id, secs, json_format)
        }
        Action::Show => {
            if redis.get(&key(ap.id, "debugging")).ok().flatten().is_none() {
                return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({ "errors": ["Provider is not currently debugging"] }))));
            }
            render(&call, &mut redis, ap.id, secs, json_format)
        }
    }
}

/// `respond_to`: the `_debug_data` partial, alone or as JSON.
fn render(
    call: &Call,
    redis: &mut RedisClient,
    id: i64,
    sections: &[(Option<&str>, &[(&str, &str)])],
    json_format: bool,
) -> Outcome {
    // the partial's leading comment block leaves a newline
    let mut html = String::from("\n");
    for (section, keys) in sections {
        let mut seen = false;
        for (k, label) in *keys {
            let Some(value) = redis.get(&key(id, k)).ok().flatten() else { continue };
            if !seen {
                if let Some(title) = section {
                    seen = true;
                    html.push_str(&format!("      <h5>\n        {}\n      </h5>\n", crate::page::nav::esc(title)));
                }
            }
            html.push_str(&format!(
                "\n    <div class=\"debug_label\">\n      {}:\n    </div>\n    <pre>{}</pre>\n",
                crate::page::nav::esc(label),
                crate::page::nav::esc(&value)
            ));
        }
    }
    if json_format {
        return Ok(call.json(json!({ "debugging": true, "debug_data": html })));
    }
    Err(Fallback("debug_data HTML format"))
}
