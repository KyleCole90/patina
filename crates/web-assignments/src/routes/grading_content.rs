//! Small routes of the wave 16 routes-grading-content group:
//! - `GET /courses/:course_id/gradebook/blank_submission` (`gradebooks#blank_submission`)
//! - the pv5 page views query API (`page_views#query`, `#poll_query`, `#query_results`,
//!   `#batch_query`, `#poll_batch_query`, `#batch_query_results`)
//! - `GET /xsd/:version.xsd` (`content_exports#xml_schema`)

pub use canvas_web_core::routes::grading_content::*;

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, header};
use axum::response::Response;
use axum::routing::{get, post};

use super::ported;
use crate::api::Fallback;
use crate::AppState;
use crate::page::{self, CourseShell, Crumb, Page, Req, Shell};

pub(super) mod pv5;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/courses/{course_id}/gradebook/blank_submission", ported(get(blank_submission)))
        .route("/api/v1/users/{user_id}/page_views/query", ported(post(pv5::query)))
        .route("/api/v1/users/{user_id}/page_views/query/{query_id}", ported(get(pv5::poll_query)))
        .route("/api/v1/users/{user_id}/page_views/query/{query_id}/results", ported(get(pv5::query_results)))
        .route("/api/v1/users/page_views/query", ported(post(pv5::batch_query)))
        .route("/api/v1/users/page_views/query/{query_id}", ported(get(pv5::poll_batch_query)))
        .route("/api/v1/users/page_views/query/{query_id}/results", ported(get(pv5::batch_query_results)))
        .route("/xsd/{file}", ported(get(xml_schema)))
}

/// `content_exports#xml_schema`: no login needed; a schema in `lib/cc/xsd`
/// is sent inline with no cache buster. An unknown version renders the 404
/// message in the application layout.
async fn xml_schema(State(app): State<AppState>, Path(file): Path<String>, req: Request) -> Response {
    let version = file.strip_suffix(".xsd").filter(|v| !v.is_empty() && !v.contains(['.', '/', '\\']));
    let body = version.and_then(|v| {
        let root = std::env::var("CANVAS_ROOT").unwrap_or_else(|_| ".".into());
        std::fs::read(std::path::Path::new(&root).join("lib/cc/xsd").join(format!("{v}.xsd"))).ok()
    });
    let (Some(version), Some(body)) = (version, body) else {
        if version.is_none() {
            return crate::routes::chrome::routing_not_found_route(State(app), req).await;
        }
        return page::serve(app, req, |_| async move {
            Err(Fallback::not_found_message_at(page::error_pages::ErrorAt {
                tab: Some("settings"),
                js_env_from_view: true,
                ..Default::default()
            }))
        }).await;
    };
    let mut res = Response::new(axum::body::Body::from(body));
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/xml"));
    if let Ok(v) = HeaderValue::from_str(&format!(
        "inline; filename=\"{version}.xsd\"; filename*=UTF-8''{version}.xsd"
    )) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    h.insert("content-transfer-encoding", HeaderValue::from_static("binary"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    res
}

/// `gradebooks#blank_submission`: `require_context`, then the view with
/// `@headers = false`. No authorization.
async fn blank_submission(State(app): State<AppState>, Path(course): Path<String>, req: Request) -> Response {
    page::serve(app, req, move |req| blank_submission_page(req, course)).await
}

async fn blank_submission_page(mut req: Req, raw_course: String) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_course)?;
    // logged out, Rails redirects to the login page before the lookup
    if req.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    // `require_context`: `api_find(Course.active, ..)`, `RecordNotFound` the 404 page
    let course_id = crate::api::find::course_id_in(&req.ctx, &raw_course).await?.ok_or(Fallback::NOT_FOUND)?;
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let l = shell.locale.as_str();
    let ctx = CourseShell::load_any_root(&req, &shell, course_id, &[]).await?;
    let no_sub = crate::redirect::html_escape(&crate::i18n::t(
        l,
        "gradebooks.blank_submission.no_submission",
        "No Submission",
        &[],
    ));
    let content = format!(
        "\n<div style=\"margin: 20px auto; width: 200px; height: 50px; font-size: 1.5em;  font-weight: bold;\">\n  {no_sub}\n</div>\n"
    );
    let mut page = ctx.page(Page {
        no_headers: true,
        content,
        active_tab: Some("grades".into()),
        crumbs: vec![Crumb::link(
            crate::i18n::t(l, "crumbs.grades", "Grades", &[]),
            format!("/courses/{course_id}/grades"),
        )],
        // the action calls no `js_env`, so the view sees a nil `@js_env`
        js_env_from_view: true,
        ..Page::default()
    });
    page.tabs = None;
    page::render(&req, &shell, page).await
}
