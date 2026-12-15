//! Pages built on the course and account shells (`page::CourseShell`,
//! `page::AccountShell`): `DeveloperKeysController#index` as HTML,
//! `AccessibilityController#index`, and `ContextController#undelete_*`.

pub use canvas_web_core::routes::context_pages::*;
mod extra;
pub(crate) mod messages;
mod undelete;

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::response::Response;
use axum::routing::{get, post};
use serde_json::{Map, json};

use super::ported;
use crate::AppState;
use crate::api::Fallback;
use crate::page;
use crate::page::{CourseShell, Crumb, Page, Req, Shell};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/accounts/{account_id}/developer_keys", ported(get(developer_keys)))
        .route("/courses/{course_id}/accessibility", ported(get(accessibility)))
        .route("/courses/{course_id}/undelete", ported(get(undelete::course_undelete_index)))
        .route("/groups/{group_id}/undelete", ported(get(undelete::group_undelete_index)))
        .route(
            "/courses/{course_id}/undelete/{asset_string}",
            ported(post(undelete::course_undelete_item)),
        )
        .route(
            "/groups/{group_id}/undelete/{asset_string}",
            ported(post(undelete::group_undelete_item)),
        )
        .route("/object_snippet", ported(post(extra::object_snippet)))
        .route(
            "/groups/{group_id}/users/{id}",
            ported(get(extra::group_roster_user)),
        )
        .route(
            "/courses/{course_id}/users/{user_id}/usage",
            ported(get(extra::course_roster_user_usage)),
        )
        .route(
            "/courses/{course_id}/users/{user_id}/usage.json",
            ported(get(extra::course_roster_user_usage)),
        )
        .route(
            "/groups/{group_id}/users/{user_id}/usage",
            ported(get(extra::group_roster_user_usage)),
        )
        .route(
            "/groups/{group_id}/users/{user_id}/usage.json",
            ported(get(extra::group_roster_user_usage)),
        )
}

async fn accessibility(State(app): State<AppState>, Path(course): Path<String>, req: Request) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| accessibility_page(req, course, headers)).await
}

/// `Course::MAX_ACCESSIBILITY_SCAN_RESOURCES`.
const MAX_SCAN_RESOURCES: i64 = 1000;

async fn accessibility_page(mut req: Req, course: String, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    req.ctx.localized = true;
    // require_user (a logged-out viewer falls back in `Shell::load`), then require_context
    let shell = Shell::load(&req).await?;
    let course = match crate::routes::courses::page_course_id(&req, &course, &headers, None).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let ctx = CourseShell::load(&req, &shell, course, &["update"]).await?;
    // check_authorized_action: the tab, then [:read, :update]
    let tab = ctx.tabs().iter().any(|t| t.id == page::nav::TabId::Builtin(page::nav::TAB_ACCESSIBILITY));
    if !tab || !(ctx.can("read") || ctx.can("update")) {
        // `render_unauthorized_action` from the before_action, before any js_env
        let opts = crate::routes::discussions::pages::CourseUnauthOpts {
            halted_before_action: true,
            js_env_from_view: true,
            ..Default::default()
        };
        return crate::routes::discussions::pages::render_course_unauthorized(&req, &shell, ctx, &headers, opts).await;
    }
    let pool = req.ctx.app.db.default_pool();
    let count = canvas_db::nav_tabs::accessibility_resource_count(pool, course).await?;
    let mut env = Map::new();
    env.insert("SCAN_DISABLED".into(), json!(count > MAX_SCAN_RESOURCES));
    let l = shell.locale.as_str();
    let a11y_title = crate::i18n::t_inferred(l, "Accessibility Checker", &[]);
    let page = ctx.page(Page {
        title: Some(a11y_title.clone()),
        js_bundles: vec!["accessibility_checker"],
        env,
        crumbs: vec![Crumb::text(a11y_title)],
        active_tab: Some("accessibility".into()),
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}
