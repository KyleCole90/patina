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
    let adv = match advantage::authorize(call, raw_course_id, all_of(&[SHOW_PROGRESS])).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    // `Course.not_completed.find`: a 404 at `verify_context`, ahead of the key checks
    if !rows::course_not_completed(&call.pool, adv.course.id, call.now_naive()).await? {
        return Err(Fallback("LTI progress on a completed course"));
    }
    // `Progress.find(params[:id])`
    let Some(id) = crate::api::find::find_id(raw_id)? else {
        return Ok(not_found());
    };
    let Some(mut p) = gradebook_rows::find_progress(&call.pool, id).await? else {
        return Ok(not_found());
    };
    // a non-assignment context renders 403, then raises on `external_tool_tag`
    if p.context_type != "Assignment" {
        return Err(Fallback("LTI progress outside an assignment"));
    }
    // `tool != Lti::ToolFinder.from_content_tag(external_tool_tag, assignment)`:
    // the tag's own tool is the one when it is this tool (active, 1.3 and
    // available here, as the Advantage checks found it)
    match lti_rows::find_assignment_external_tool_tag(&call.pool, p.context_id).await? {
        Some(tag) if tag.content_type.as_deref() == Some("ContextExternalTool") && tag.content_id == Some(adv.tool.id) => {}
        Some(tag) if tag.content_type.as_deref() == Some("ContextExternalTool") => {
            return Err(Fallback("LTI progress tool lookup by URL"));
        }
        _ => {
            return Ok(render_error(
                StatusCode::UNPROCESSABLE_ENTITY,
                "unprocessable_entity",
                "Progress associated with Assignment that isn't linked to this Tool",
            ));
        }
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
