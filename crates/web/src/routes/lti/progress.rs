//! `Lti::IMS::ProgressController#show`: the Advantage checks (the context is
//! `Course.not_completed`), then `verify_assignment_tool_association`, then
//! `progress_json` with the LTI `url`.

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::{gradebook_rows, lti_ags as rows, lti_rows};

use super::advantage::{self, all_of, not_found, render_error};
use super::ags_line_items::cache_headers;
use super::ims_services::{ServiceCall, serve_lti_service};
use crate::AppState;
use crate::api::Fallback;

const SHOW_PROGRESS: &str = "https://canvas.instructure.com/lti-ags/progress/scope/show";

pub async fn show(State(app): State<AppState>, Path((course_id, id)): Path<(String, String)>, req: Request) -> Response {
    cache_headers(serve_lti_service(app, req, move |call| async move { action(&call, &course_id, &id).await }).await)
}

async fn action(call: &ServiceCall, raw_course_id: &str, raw_id: &str) -> Result<Response, Fallback> {
    let pool = &call.pool;
    // `authenticate_request` -> `verify_context` (`Course.not_completed.find`) -> `usable_in` -> `find_tool`
    let key = match advantage::authenticate(call, all_of(&[SHOW_PROGRESS])).await? {
        Ok(k) => k,
        Err(res) => return Ok(res),
    };
    let shard = call.default_shard().await?;
    let cid = call.local_id(raw_course_id, shard)?;
    let Some(course) = lti_rows::find_course(pool, cid).await? else {
        return Ok(not_found());
    };
    if !rows::course_not_completed(pool, course.id, call.now_naive()).await? {
        return Ok(not_found());
    }
    if !advantage::usable_in(call, &key.key, course.account_id, course.root_account_id).await? {
        return Ok(render_error(StatusCode::UNAUTHORIZED, "unauthorized", "Invalid Developer Key"));
    }
    let tool = match advantage::find_tool(call, key.key.id, Some(course.id), course.account_id, course.root_account_id).await? {
        Ok(t) => t,
        Err(res) => return Ok(res),
    };
    // `Progress.find(params[:id])`
    let Some(id) = crate::api::find::find_id(raw_id)? else {
        return Ok(not_found());
    };
    let Some(mut p) = gradebook_rows::find_progress(pool, id).await? else {
        return Ok(not_found());
    };
    // a non-assignment context renders 403, then raises on `external_tool_tag`
    if p.context_type != "Assignment" {
        return Err(Fallback("LTI progress outside an assignment"));
    }
    // `tool != Lti::ToolFinder.from_content_tag(external_tool_tag, assignment)`
    let linked_ok = match lti_rows::find_assignment_external_tool_tag(pool, p.context_id).await? {
        Some(tag) if tag.content_type.as_deref() == Some("ContextExternalTool") && tag.content_id == Some(tool.id) => true,
        Some(tag) if tag.content_type.as_deref() == Some("ContextExternalTool") => {
            if let Some(url) = tag.url.as_deref().filter(|u| !u.is_empty()) {
                let contexts = super::tool_finder::course_contexts(pool, course.id, course.account_id).await?;
                let mut ranked = super::tool_finder::potential_matching_tools(pool, &contexts, false, None, None).await?;
                ranked.retain(|r| !matches!(r.tool.workflow_state.as_str(), "deleted" | "disabled"));
                match super::tool_finder::find_matching_tool(url, &ranked) {
                    super::tool_finder::Match::Tool(found) => found.id == tool.id,
                    super::tool_finder::Match::None => false,
                    super::tool_finder::Match::Ambiguous => return Err(Fallback("LTI progress tool lookup ambiguous")),
                }
            } else {
                false
            }
        }
        _ => false,
    };
    if !linked_ok {
        return Ok(render_error(
            StatusCode::UNPROCESSABLE_ENTITY,
            "unprocessable_entity",
            "Progress associated with Assignment that isn't linked to this Tool",
        ));
    }
    if matches!(p.workflow_state.as_str(), "queued" | "running") {
        p.results = None;
    }
    let mut body = crate::routes::gradebook::progress_json(&p, &call.origin)?;
    // `progress_json` sets `url` before `results`; the LTI url replaces it in place
    if let Some(m) = body.as_object_mut() {
        let results = m.remove("results");
        m.insert("url".into(), serde_json::json!(format!("{}/api/lti/courses/{raw_course_id}/progress/{raw_id}", call.origin)));
        if let Some(r) = results {
            m.insert("results".into(), r);
        }
    }
    Ok(call.json(StatusCode::OK, body))
}
