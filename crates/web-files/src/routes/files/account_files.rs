//! `GET /accounts/:account_id/files` (`FilesController#index` -> `react_files`).
//! Rails reads `Account::TAB_FILES`, which doesn't exist, so every user it
//! authorizes gets the 500 page for that `NameError`.

use axum::extract::{Path, Request, State};
use axum::http::header;
use axum::response::Response;

use crate::AppState;
use crate::api::Fallback;
use crate::page::{self, AccountShell, Page, Shell};
use crate::rescue::{Action, Raised, RequestFacts, server_error};
use crate::routes::auth::login_redirect;

const FILE_RIGHTS: [&str; 4] = ["read_files", "manage_files_add", "manage_files_edit", "manage_files_delete"];

pub(super) async fn account_files_html(State(app): State<AppState>, Path(raw): Path<String>, req: Request) -> Response {
    let headers = req.headers().clone();
    let cookie = req.headers().get(header::COOKIE).and_then(|v| v.to_str().ok()).map(str::to_string);
    // `request.format`: the first of `request.formats` (`*/*` is `html?`)
    let format = crate::api::format::request_formats(req.headers(), crate::api::format::Format::None).first().copied();
    let (parts, body) = req.into_parts();
    let facts = RequestFacts::new(&parts);
    let req = Request::from_parts(parts, body);
    page::serve(app, req, move |r| async move {
        // `get_context`: `api_find(Account, params[:account_id])`, else the 404 page
        let pool = r.ctx.app.db.default_pool();
        let aid = match crate::api::find::account_id(&r.ctx, &raw).await? {
            Some(aid) if canvas_db::auth_rows::find_account(pool, aid).await?.is_some_and(|a| a.workflow_state != "deleted") => aid,
            _ => return crate::page::error_pages::not_found_page(&r, &headers, None).await,
        };
        // `react_files`: `render body: ..., status: :bad_request` unless `request.format.html?`
        match format {
            Some("html" | "*/*") => {}
            Some(sym) => {
                use axum::response::IntoResponse;
                let mut res = (axum::http::StatusCode::BAD_REQUEST, format!("endpoint does not support {sym}")).into_response();
                let h = res.headers_mut();
                h.insert(header::CONTENT_TYPE, axum::http::HeaderValue::from_static("text/plain; charset=utf-8"));
                h.insert(header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-store"));
                h.insert(header::PRAGMA, axum::http::HeaderValue::from_static("no-cache"));
                return Ok(res);
            }
            None => return Err(Fallback::nil_method("html?")),
        }
        if r.ctx.login.is_none() {
            // `authorized_action(@context, nil, ...)`
            return login_redirect::unauthorized_to_login(&r, cookie.as_deref()).map(login_redirect::no_cache);
        }
        let shell = Shell::load(&r).await?;
        let ctx = AccountShell::load(&r, &shell, aid, &FILE_RIGHTS).await?;
        if !FILE_RIGHTS.iter().any(|right| ctx.can(right)) {
            return unauthorized(&r, &shell, ctx).await;
        }
        // `tab_enabled?(@context.class::TAB_FILES)`
        let act = Action {
            controller: "files",
            action: "index",
            path_params: &[("account_id", &raw)],
            format_json: false,
            context: Some(("Account", aid)),
        };
        let raised = Raised { class: "NameError", message: "uninitialized constant Account::TAB_FILES" };
        let mut page = ctx.page(Page { active_tab: Some("files".into()), ..Page::default() });
        page.crumbs.clear();
        page.crumb_ids.clear();
        server_error(&r, &shell, &facts, &act, &raised, page).await
    })
    .await
}

/// `render_unauthorized_action` from `react_files`: the account 401 page
/// with the files tab active and the action's padded title.
async fn unauthorized(req: &page::Req, shell: &Shell, ctx: AccountShell) -> Result<Response, Fallback> {
    use axum::http::{HeaderValue, StatusCode};
    let l = shell.locale.as_str();
    let esc = crate::redirect::html_escape;
    let heading = esc(&crate::i18n::t_inferred(l, "Access Denied", &[]));
    let body_msg = esc(&crate::i18n::t_inferred(l, "You don't have access to view this resource.", &[]));
    let content = format!(
        "<div id=\"unauthorized_message\" class=\"ic-Error-page\">\n\
      <img class=\"ic-Error-img\" role=\"presentation\" alt=\"\" aria-hidden=\"true\" src=\"/images/401_permissions.svg\">\n\
      <h1>{heading}</h1>\n\
      <p>\n  {body_msg}\n</p>\n\
    </div>"
    );
    let title = crate::i18n::t(l, "shared.unauthorized.titles.unauthorized_action", "Unauthorized", &[]);
    let mut page = ctx.page(Page {
        title: Some(format!("  {title}\n")),
        body_classes: vec!["full-width"],
        content,
        active_tab: Some("files".into()),
        js_env_from_view: true,
        ..Page::default()
    });
    page.tabs = None;
    page.crumbs.clear();
    let mut res = page::render(req, shell, page).await?;
    *res.status_mut() = StatusCode::UNAUTHORIZED;
    res.headers_mut().insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(res)
}
