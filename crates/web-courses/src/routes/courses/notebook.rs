//! `NotebookController#index` (`GET /courses/:course_id/notebook`): always
//! the 404 page. The controller loads no context, so the page has no course
//! navigation.

use axum::extract::{Path, Request, State};
use axum::response::Response;

use crate::AppState;
use crate::api::Fallback;
use crate::page::{self, Page, Req, Shell};

pub async fn index(State(app): State<AppState>, Path(_course_id): Path<String>, req: Request) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |r| index_page(r, headers)).await
}

async fn index_page(mut req: Req, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    if req.ctx.login.is_none() {
        // `require_user`'s login redirect
        return Err(Fallback::LOGIN_REQUIRED);
    }
    if !req.html_format {
        // `render template:` has only an HTML template: Rails rescues
        // MissingTemplate at :info, without an ErrorReport
        req.ctx.localized = true;
        return crate::page::error_pages::render_missing_template_at(&mut req, &headers, Default::default()).await;
    }
    let shell = Shell::load(&req).await?;
    let p = Page { js_env_from_view: true, ..Page::default() };
    crate::page::error_pages::render_404_message(&req, &shell, &headers, p).await
}
