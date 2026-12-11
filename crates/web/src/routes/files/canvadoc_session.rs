//! `canvadoc_sessions#create` (`POST /api/v1/canvadoc_session`) for a
//! student annotating their own submission while Canvadocs is off: the
//! annotation context's launch id and a nil `canvadocs_session_url`
//! (`Attachment#canvadocable?` is false). Canvadocs set up, or a viewer
//! other than the submitter, goes to Rails.
//!
//! `canvadoc_sessions#show` (`GET /api/v1/canvadoc_session`) up to the
//! Canvadocs service: the signed blob's checks, and the 404 for a file that
//! isn't `canvadocable?` because Canvadocs is off.

use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::media_services_rows as db;
use serde_json::json;

use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Param};

pub(super) async fn show(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, show_action).await
}

fn plain(status: StatusCode, body: &'static str) -> Response {
    use axum::response::IntoResponse;
    let mut res = (status, body).into_response();
    res.headers_mut().insert(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    res
}

async fn show_action(call: Call) -> Result<Response, Fallback> {
    // `params[:hmac] && params[:blob]`
    let unauthorized = || Ok(plain(StatusCode::UNAUTHORIZED, "unauthorized"));
    let to_opt_str = |p: Option<&Param>| -> Option<Result<String, ()>> {
        match p {
            None | Some(Param::Null) => None,
            Some(Param::Str(s)) => Some(Ok(s.clone())),
            Some(Param::Num(n)) => Some(Ok(n.clone())),
            Some(Param::Bool(b)) => Some(Ok(if *b { "true" } else { "false" }.into())),
            Some(_) => Some(Err(())),
        }
    };
    let (Some(hmac_r), Some(blob_r)) = (to_opt_str(call.params.value("hmac")), to_opt_str(call.params.value("blob"))) else {
        return Ok(plain(StatusCode::BAD_REQUEST, "Missing HMAC and blob"));
    };
    let (Ok(hmac), Ok(blob)) = (hmac_r, blob_r) else {
        return unauthorized();
    };
    // `extract_blob`: a `HmacHelper::Error` is captured at :info (no
    // ErrorReport) and answers 401
    let keys = &call.ctx.app.encryption_keys;
    if !keys.iter().any(|k| crate::routes::lti::crypto::hmac_sha1_hex(&blob, k) == hmac) {
        return unauthorized();
    }
    let parsed = match serde_json::from_str::<serde_json::Value>(&blob) {
        Ok(serde_json::Value::Object(map)) => map,
        Ok(_) => return Err(Fallback("canvadoc_session non-object blob")),
        Err(_) => return unauthorized(),
    };
    let pool = call.ctx.app.db.default_pool();
    let me = match &call.ctx.login {
        Some(l) => Some(crate::routes::speedgrader::common::global_id(pool, l.user.id).await?),
        None => None,
    };
    // `blob["user_id"] != @current_user.try(:global_id)`, `blob["type"] != "canvadoc"`
    let user_ok = match (parsed.get("user_id"), me) {
        (None | Some(serde_json::Value::Null), None) => true,
        (Some(serde_json::Value::Number(n)), Some(me)) => {
            n.as_i64() == Some(me) || n.as_f64() == Some(me as f64)
        }
        _ => false,
    };
    if !user_ok || parsed.get("type") != Some(&json!("canvadoc")) {
        return unauthorized();
    }
    // `Attachment.find(blob["attachment_id"])`
    let id = match parsed.get("attachment_id") {
        Some(serde_json::Value::Number(n)) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Some(serde_json::Value::String(s)) => ruby_to_i(s).map(i64::from).filter(|&v| v > 0 || s.trim_start().starts_with('0')),
        _ => None,
    };
    let found = match id {
        Some(id) => canvas_db::files_store::attachment_by_id(pool, id).await?.is_some(),
        None => false,
    };
    if !found {
        return Ok(call.error(ApiError::NotFound));
    }
    // `canvadocable?` needs `Canvadocs.enabled?`
    if db::plugin_setting_exists(pool, "canvadocs").await? {
        return Err(Fallback("canvadoc_session show canvadocs configured"));
    }
    Ok(plain(StatusCode::NOT_FOUND, "Not found"))
}

pub(super) async fn create(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, action).await
}

fn param(call: &Call, name: &str) -> Option<String> {
    match call.params.value(name) {
        Some(Param::Str(s)) if !s.is_empty() => Some(s.clone()),
        Some(Param::Num(n)) if !n.is_empty() => Some(n.clone()),
        Some(Param::Bool(b)) => Some(if *b { "true" } else { "false" }.into()),
        _ => None,
    }
}

/// Ruby `String#to_i`: optional leading sign + decimal digits, else 0.
fn ruby_to_i(s: &str) -> Option<i32> {
    let t = s.trim_start();
    let (neg, rest) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    let end = rest.bytes().take_while(u8::is_ascii_digit).count();
    if end == 0 {
        return Some(0);
    }
    let abs = rest[..end].parse::<i64>().ok()?;
    let val = if neg { -abs } else { abs };
    i32::try_from(val).ok()
}

fn missing_param(call: &Call, name: &str) -> Response {
    call.error(ApiError::Json(
        StatusCode::BAD_REQUEST,
        json!({ "errors": [{ "message": format!("{name} is missing") }] }),
    ))
}

async fn action(call: Call) -> Result<Response, Fallback> {
    let Some(login) = &call.ctx.login else {
        return Ok(call.error(ApiError::Unauthenticated));
    };
    let me = login.user.id;
    // `params.require([:submission_attempt, :submission_id])`
    let Some(attempt) = param(&call, "submission_attempt") else {
        return Ok(missing_param(&call, "submission_attempt"));
    };
    let Some(raw_id) = param(&call, "submission_id") else {
        return Ok(missing_param(&call, "submission_id"));
    };
    let Ok(id) = raw_id.parse::<i64>() else {
        return Ok(super::unauthorized(&call));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(sub) = db::annotation_submission(pool, id).await? else {
        return Ok(super::unauthorized(&call));
    };
    // `authorized_action(submission, @current_user, :read)`: the submitter
    // of a published assignment; other readers need the full policy
    if sub.user_id != me || sub.assignment_workflow_state != "published" {
        return Err(Fallback("canvadoc_session reader other than the submitter"));
    }
    let Some(attachment_id) = sub.annotatable_attachment_id else {
        return Ok(super::unauthorized(&call));
    };
    // `canvadoc_url` asks `Canvadocs.enabled?`, decided before any write
    if db::plugin_setting_exists(pool, "canvadocs").await? {
        return Err(Fallback("canvadoc_session canvadocs configured"));
    }
    let draft = attempt == "draft";
    if draft {
        // `attempts_left == 0`
        if let Some(allowed) = sub.allowed_attempts.filter(|a| *a >= 0) {
            let left = (allowed + sub.extra_attempts.unwrap_or(0) - sub.attempt.unwrap_or(0)).max(0);
            if left == 0 {
                return Ok(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "error": "There are no more attempts available for this submission" }),
                )));
            }
        }
    }
    let launch_id = if draft {
        match db::annotation_context_launch_id(pool, sub.id, Some(attachment_id), None).await? {
            Some(l) => Some(l),
            None => {
                let root = sub.root_account_id.unwrap_or(call.ctx.domain_root_account.id);
                let mut b = [0u8; 20];
                getrandom::fill(&mut b).expect("OS randomness");
                let launch: String = b.iter().map(|x| format!("{x:02x}")).collect();
                // write-safety: Rails' rerun finds the context
                db::insert_draft_annotation_context(pool, sub.id, attachment_id, root, &launch, call.ctx.clock.now_naive())
                    .await?;
                Some(launch)
            }
        }
    } else {
        // `submission_attempt.to_i`
        match ruby_to_i(&attempt) {
            Some(n) => db::annotation_context_launch_id(pool, sub.id, None, Some(n)).await?,
            None => None,
        }
    };
    let Some(launch_id) = launch_id else {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "error": "No annotations associated with that submission_attempt" }),
        )));
    };
    // the submitter can read their own annotation contexts
    Ok(call.json(json!({
        "annotation_context_launch_id": launch_id,
        "canvadocs_session_url": null,
    })))
}
