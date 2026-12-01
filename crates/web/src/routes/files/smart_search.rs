//! `GET /courses/:course_id/search` (`SmartSearchController#show`).
//!
//! `SmartSearch.smart_search_available?` needs a Bedrock client, and the
//! test servers have no Bedrock credentials, so Rails always answers
//! `render_unauthorized_action` here, whatever the feature flag says.

use axum::extract::{Path, Request, State};
use axum::response::Response;

use crate::AppState;
use crate::api::Fallback;
use crate::page::{self, CourseShell, Req, Shell};
use crate::routes::discussions::pages::{CourseUnauthOpts, render_course_unauthorized};

pub async fn show(State(app): State<AppState>, Path(course): Path<String>, req: Request) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| show_page(req, course, headers)).await
}

async fn show_page(req: Req, course: String, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    if !req.ctx.app.test_mode {
        return Err(Fallback("smart_search outside test mode (Bedrock)"));
    }
    let course: i64 = course.parse().map_err(|_| Fallback("non-numeric id"))?;
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load(&req, &shell, course, &[]).await?;
    render_course_unauthorized(&req, &shell, ctx, &headers, CourseUnauthOpts::default()).await
}
