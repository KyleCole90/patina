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
    let hv = |n: &str| headers.get(n).and_then(|v| v.to_str().ok());
    let html = hv("accept").is_some_and(|a| a.starts_with("text/html"));
    // `fix_xhr_requests` makes an XHR's html format js: `format.all`'s plain 401s
    let js = html
        && hv("x-requested-with").is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"))
        && !req.params.get("html_xhr").is_some_and(|v| !v.is_empty());
    // `require_user` runs before `require_context`
    if req.ctx.login.is_none() {
        if !html {
            return Err(Fallback("smart_search require_user format"));
        }
        if js {
            return Ok(plain_401("Unauthenticated"));
        }
        return crate::routes::auth::login_redirect::redirect_to_login(&req, hv("cookie"));
    }
    let course = match crate::routes::courses::page_course_id(&req, &course, &headers, None).await? {
        Ok(id) => id,
        Err(page) => return Ok(page),
    };
    if js {
        // `render_unauthorized_action` sets no-cache headers first
        return Ok(crate::routes::auth::login_redirect::no_cache(plain_401("Unauthorized")));
    }
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load(&req, &shell, course, &[]).await?;
    // `show` calls no `js_env` before `render_unauthorized_action`
    let opts = CourseUnauthOpts { js_env_from_view: true, ..CourseUnauthOpts::default() };
    render_course_unauthorized(&req, &shell, ctx, &headers, opts).await
}

fn plain_401(body: &'static str) -> Response {
    use axum::http::{HeaderValue, StatusCode, header};
    let mut res = axum::response::IntoResponse::into_response((StatusCode::UNAUTHORIZED, body));
    res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain; charset=utf-8"));
    res
}
