//! `GET /{courses,accounts,groups}/:id/external_tools/:external_tool_id/finished`
//! (`external_tools#finished`): the page a tool sends the user to when it is
//! done, with `@headers = false`.

use axum::extract::{Path, Request, State};
use axum::response::Response;

use crate::AppState;
use crate::api::Fallback;
use crate::page::nav::esc;
use crate::page::{self, AccountShell, CourseShell, GroupShell, Page, Shell};

enum Ctx {
    Course,
    Account,
    Group,
}

pub async fn course_finished(State(app): State<AppState>, Path((id, _tool)): Path<(String, String)>, req: Request) -> Response {
    page::serve(app, req, move |req| async move { finished(req, Ctx::Course, id).await }).await
}

pub async fn account_finished(State(app): State<AppState>, Path((id, _tool)): Path<(String, String)>, req: Request) -> Response {
    page::serve(app, req, move |req| async move { finished(req, Ctx::Account, id).await }).await
}

pub async fn group_finished(State(app): State<AppState>, Path((id, _tool)): Path<(String, String)>, req: Request) -> Response {
    page::serve(app, req, move |req| async move { finished(req, Ctx::Group, id).await }).await
}

/// `external_tools/finished.html.erb`
fn content(req: &page::Req, locale: &str) -> Result<String, Fallback> {
    let param = |k: &str| -> Result<Option<String>, Fallback> {
        match req.params.value(k) {
            None => Ok(None),
            Some(v) => v.text().map(|s| Some(s.to_string())).ok_or(Fallback("finished non-string message param")),
        }
    };
    let body = match param("lti_errormsg")? {
        Some(err) => {
            let title = esc(&crate::i18n::t(locale, "external_tools.finished.load_failure_title", "Tool Failed to Load", &[]));
            let msg = esc(&crate::i18n::t(
                locale,
                "external_tools.finished.load_failure_message",
                "There was a problem loading the specified tool. Please contact your administrator if these problems persist.",
                &[],
            ));
            format!(
                "    <h2>{title}</h2>\n    {msg}\n    <div class=\"error\" style=\"color: #a40; margin-top: 20px;\">\n      {}\n    </div>\n",
                esc(&err)
            )
        }
        None => {
            let title = esc(&crate::i18n::t(locale, "external_tools.finished.load_success_title", "Tool Use Finished", &[]));
            let msg = esc(&crate::i18n::t(
                locale,
                "external_tools.finished.load_success_message",
                "You are free to navigate away from this page.",
                &[],
            ));
            format!(
                "    <h2>{title}</h2>\n    {msg}\n    <div class=\"error\" style=\"color: #a40; margin-top: 20px;\">\n      {}\n    </div>\n",
                esc(&param("lti_msg")?.unwrap_or_default())
            )
        }
    };
    Ok(format!("\n\n<div style=\"margin: 50px auto; width: 400px;\">\n{body}</div>\n"))
}

async fn finished(mut req: page::Req, kind: Ctx, raw_id: String) -> Result<Response, Fallback> {
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    // `require_context`: `api_find(Course.active | Account.active | Group.active, ...)`
    let id = match kind {
        Ctx::Course => crate::api::find::course_id_in(&req.ctx, &raw_id).await?,
        Ctx::Account => crate::api::find::account_id(&req.ctx, &raw_id).await?,
        Ctx::Group => crate::api::find::group_id(&req.ctx, &raw_id).await?,
    };
    let id = id.ok_or(Fallback::NOT_FOUND)?;
    let mut page = Page { content: content(&req, &shell.locale)?, no_headers: true, ..Page::default() };
    // `require_context`, then `require_access_to_context`
    page = match kind {
        Ctx::Course => {
            let cs = CourseShell::load_any_root(&req, &shell, id, &["read"]).await?;
            if !cs.can("read") {
                return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt { page_no_cache: true, ..crate::page::error_pages::ErrorAt::new("Course", id, None) }));
            }
            cs.page(page)
        }
        Ctx::Account => {
            if req.ctx.login.is_none() {
                return Err(Fallback::LOGIN_REQUIRED);
            }
            // `active_path?` is false under `external_tools` in an account
            let mut page = AccountShell::load(&req, &shell, id, &[]).await?.page(page);
            page.account_external_tool = true;
            page
        }
        Ctx::Group => {
            let gs = GroupShell::load_any_root(&req, &shell, id, &["read"]).await?;
            if !gs.can("read") {
                return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt { page_no_cache: true, ..crate::page::error_pages::ErrorAt::new("Group", id, None) }));
            }
            gs.page(page)
        }
    };
    page.no_headers = true;
    // no left-side menu, and `js_env` first runs from the layout's body
    page.tabs = None;
    page.js_env_from_view = true;
    page::render(&req, &shell, page).await
}
