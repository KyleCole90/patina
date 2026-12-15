//! `GET /courses/:course_id/search` (`SmartSearchController#show`).

//! The page checks Bedrock availability but only a query invokes the model.

use axum::extract::{Path, Request, State};
use axum::response::Response;

use crate::AppState;
use crate::api::Fallback;
use crate::page::{self, CourseShell, Req, Shell};
use crate::routes::discussions::pages::{CourseUnauthOpts, render_course_unauthorized};

pub async fn show(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| show_page(req, course, headers)).await
}

async fn show_page(
    req: Req,
    course: String,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    let hv = |n: &str| headers.get(n).and_then(|v| v.to_str().ok());
    let html = req.html_format || hv("accept").is_some_and(|a| a.starts_with("application/pdf"));
    // `fix_xhr_requests` makes an XHR's html format js: `format.all`'s plain 401s
    let js = html
        && hv("x-requested-with").is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"))
        && !req.params.get("html_xhr").is_some_and(|v| !v.is_empty());
    // `require_user` runs before `require_context`
    if req
        .ctx
        .login
        .as_ref()
        .and_then(|login| login.pseudonym.as_ref())
        .is_none()
    {
        if hv("accept").is_some_and(|a| a.starts_with("application/json")) {
            let res = page::error_pages::json_unauthorized(
                crate::api::Encoding::from_headers(&headers),
                req.ctx.login.is_some(),
                false,
            );
            return Ok(crate::routes::auth::login_redirect::halted_before_cache_buster(res));
        }
        if !html {
            return Ok(plain_401("Unauthenticated"));
        }
        if js {
            return Ok(plain_401("Unauthenticated"));
        }
        return crate::routes::auth::login_redirect::redirect_to_login(&req, hv("cookie"));
    }
    let course = match crate::routes::courses::page_course_id(&req, &course, &headers, None).await?
    {
        Ok(id) => id,
        Err(page) => return Ok(page),
    };
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load(&req, &shell, course, &[]).await?;
    if ctx.smart_search_available() {
        if !ctx.tab_enabled(page::nav::TAB_SEARCH) {
            return crate::routes::discussions::pages::redirect_course_tab_disabled(
                &req,
                &headers,
                &shell.base_url,
                course,
            );
        }
        let crumbs = vec![
            page::nav::Crumb::link(
                ctx.course.name.clone().unwrap_or_default(),
                format!("/courses/{course}"),
            ),
            page::nav::Crumb::link("IgniteAI Search", format!("/courses/{course}/search")),
        ];
        let page = ctx.page_k5_mode(
            &shell,
            page::Page {
                title: Some("Search".into()),
                js_env_from_view: true,
                active_tab: Some("search".into()),
                crumbs,
                content: r#"<div id="search_app"></div>"#.into(),
                ..Default::default()
            },
        );
        return page::render(&req, &shell, page).await;
    }
    if js {
        return Ok(crate::routes::auth::login_redirect::no_cache(plain_401(
            "Unauthorized",
        )));
    }
    // `show` calls no `js_env` before `render_unauthorized_action`
    let opts = CourseUnauthOpts {
        js_env_from_view: true,
        ..CourseUnauthOpts::default()
    };
    render_course_unauthorized(&req, &shell, ctx, &headers, opts).await
}

fn plain_401(body: &'static str) -> Response {
    use axum::http::{HeaderValue, StatusCode, header};
    let mut res = axum::response::IntoResponse::into_response((StatusCode::UNAUTHORIZED, body));
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    res
}
