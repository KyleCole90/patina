//! `NotebookController#index` (`GET /courses/:course_id/notebook`): always
//! the 404 page. The controller loads no context, so the page has no course
//! navigation.

use axum::extract::{Path, Request, State};
use axum::http::{StatusCode, header};
use axum::response::Response;

use crate::AppState;
use crate::api::Fallback;
use crate::page::{self, Page, Req, Shell};

pub async fn index(State(app): State<AppState>, Path(_course_id): Path<String>, req: Request) -> Response {
    let referer = req.headers().contains_key(header::REFERER);
    page::serve(app, req, move |r| index_page(r, referer)).await
}

async fn index_page(req: Req, referer: bool) -> Result<Response, Fallback> {
    if req.ctx.login.is_none() {
        // `require_user`'s login redirect
        return Err(Fallback("notebook#index logged out"));
    }
    if !req.html_format {
        // `render template:` has no template for other formats
        return Err(Fallback("notebook#index non-HTML format"));
    }
    // `send_broken_content!` reads the referer
    if referer {
        return Err(Fallback("404_message referer send_broken_content"));
    }
    let shell = Shell::load(&req).await?;
    let l = shell.locale.as_str();
    let heading = crate::redirect::html_escape(&crate::i18n::t(l, "shared.errors.404_message.headings.page", "Page Not Found", &[]));
    let page = Page {
        title: Some(crate::i18n::t(l, "shared.errors.404_message.title", "Page Not Found", &[])),
        js_bundles: vec!["not_found_index"],
        css_bundles: vec!["not_found_index"],
        js_env_from_view: true,
        content: format!(
            "<div>\n  <div id=\"not_found_root\"></div>\n\n<div class=\"ic-Error-page\">\n  <h1>{heading}</h1>\n</div>\n</div>"
        ),
        ..Page::default()
    };
    let mut res = page::render(&req, &shell, page).await?;
    *res.status_mut() = StatusCode::NOT_FOUND;
    Ok(res)
}
