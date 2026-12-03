//! `canvadoc_sessions#create` (`POST /api/v1/canvadoc_session`) for a
//! student annotating their own submission while Canvadocs is off: the
//! annotation context's launch id and a nil `canvadocs_session_url`
//! (`Attachment#canvadocable?` is false). Canvadocs set up, or a viewer
//! other than the submitter, goes to Rails.

use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::media_services_rows as db;
use serde_json::json;

use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Param};

pub(super) async fn create(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, action).await
}

fn param(call: &Call, name: &str) -> Result<Option<String>, Fallback> {
    match call.params.value(name) {
        None | Some(Param::Null) => Ok(None),
        Some(Param::Str(s)) => Ok(Some(s.clone())),
        Some(Param::Num(n)) => Ok(Some(n.clone())),
        Some(_) => Err(Fallback("canvadoc_session param shape")),
    }
}

async fn action(call: Call) -> Result<Response, Fallback> {
    let Some(login) = &call.ctx.login else {
        return Ok(call.error(ApiError::Unauthenticated));
    };
    let me = login.user.id;
    // `params.require([:submission_attempt, :submission_id])`
    let (Some(attempt), Some(raw_id)) = (param(&call, "submission_attempt")?, param(&call, "submission_id")?) else {
        return Err(Fallback("canvadoc_session missing param"));
    };
    if attempt.is_empty() || raw_id.is_empty() {
        return Err(Fallback("canvadoc_session missing param"));
    }
    let id: i64 = raw_id.parse().map_err(|_| Fallback("canvadoc_session submission id"))?;
    let pool = call.ctx.app.db.default_pool();
    let Some(sub) = db::annotation_submission(pool, id).await? else {
        return Err(Fallback("canvadoc_session submission not found"));
    };
    // `authorized_action(submission, @current_user, :read)`: the submitter
    // of a published assignment; other readers need the full policy
    if sub.user_id != me || sub.assignment_workflow_state != "published" {
        return Err(Fallback("canvadoc_session reader other than the submitter"));
    }
    let Some(attachment_id) = sub.annotatable_attachment_id else {
        return Err(Fallback("canvadoc_session no annotatable attachment"));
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
                let root = sub.root_account_id.ok_or(Fallback("canvadoc_session root account"))?;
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
        let digits: String = attempt.trim_start().chars().take_while(|c| c.is_ascii_digit()).collect();
        let n: i32 = if digits.is_empty() { 0 } else { digits.parse().map_err(|_| Fallback("canvadoc_session attempt"))? };
        if attempt.trim_start().starts_with(['-', '+']) {
            return Err(Fallback("canvadoc_session signed attempt"));
        }
        db::annotation_context_launch_id(pool, sub.id, None, Some(n)).await?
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
