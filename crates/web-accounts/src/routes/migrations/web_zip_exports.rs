//! `WebZipExportsController` API routes:
//! - `GET /api/v1/courses/:course_id/web_zip_exports` (`index`)
//! - `GET /api/v1/courses/:course_id/web_zip_exports/:id` (`show`)

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::response::Response;
use axum::routing::get;
use canvas_db::migrations_rows as db;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};
use serde_json::Value;

use super::epub_exports::serialize_epub_export;
use super::{Outcome, Perm, not_found, where_param, resolve_course};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page};
use crate::page::error_pages::ErrorAt;
use crate::routes::ported;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/courses/{course_id}/web_zip_exports", ported(get(index)))
        .route("/api/v1/courses/{course_id}/web_zip_exports/{id}", ported(get(show)))
}

async fn index(State(app): State<AppState>, Path(course_id): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| index_action(call, course_id)).await
}

async fn show(State(app): State<AppState>, Path((course_id, id)): Path<(String, String)>, req: Request) -> Response {
    let parts = crate::routes::lti::ims_services::parts_snapshot(&req);
    api::serve(app, req, move |call| show_action(call, course_id, id, parts)).await
}

/// `render_unauthorized_action` as this controller answers it: no
/// `no-store` headers.
fn unauthorized(call: &Call) -> Response {
    call.error(if call.ctx.login.is_some() { ApiError::Unauthorized } else { ApiError::Unauthenticated })
}

/// `require_context` then `check_feature_enabled`. `Ok(Err(res))` is the
/// answer Rails gives before the action runs.
async fn course_context(call: &Call, raw: &str) -> Result<Result<db::MigrationCourseRow, Response>, Fallback> {
    let Some(course) = resolve_course(call, raw).await? else {
        return Ok(Err(not_found(call)));
    };
    if course.workflow_state == "deleted" {
        return Ok(Err(not_found(call)));
    }
    let pool = call.ctx.app.db.default_pool();
    let (account, own) = super::super::courses::offline_web_export_enabled(pool, course.id, course.account_id).await?;
    if !(account && own) {
        // `render status: :not_found, template: "shared/errors/404_message"`,
        // outside `respond_to`: the HTML page, even for the API
        return Err(Fallback::not_found_message_at(ErrorAt {
            page_no_cache: true,
            ..ErrorAt::new("Course", course.id, None)
        }));
    }
    Ok(Ok(course))
}

/// `web_zip_export_json`: `api_json` (no permissions) with its progress and
/// zip attachment.
async fn web_zip_json(call: &Call, export: &db::EpubExportRow) -> Result<Value, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let progresses = db::find_progress_by_contexts(pool, "EpubExport", &[export.id]).await?;
    let atts = db::epub_attachment_ids(pool, &[export.id]).await?;
    let zip = atts.get(&export.id).and_then(|p| p.1);
    let mut v = serialize_epub_export(call, export, progresses.get(&export.id), (None, zip), false, false).await?;
    let obj = v.as_object_mut().expect("serialize_epub_export builds an object");
    obj.remove("permissions");
    Ok(v)
}

async fn index_action(call: Call, raw_course: String) -> Outcome {
    let course = match course_context(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            p.grants(c, me.map(UserId), "participate_as_student") || p.grants(c, me.map(UserId), "read_as_admin")
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }
    let pool = call.ctx.app.db.default_pool();
    // `@context.web_zip_exports.visible_to(@current_user).order(created_at: :desc)`
    let exports = match me {
        Some(uid) => db::course_web_zip_exports(pool, course.id, uid).await?,
        None => Vec::new(),
    };
    let page = Page::from_params(&call.params, exports.len()).ok_or(Fallback::INVALID_PAGE)?;
    let base = format!("{}/api/v1/courses/{}/web_zip_exports", call.origin, raw_course);
    let mut out = Vec::new();
    for e in page.slice(&exports) {
        out.push(web_zip_json(&call, e).await?);
    }
    Ok(api::with_link(call.json(Value::Array(out)), &page.link_header(&base, &call.params)))
}

async fn show_action(call: Call, raw_course: String, raw_id: String, parts: axum::http::request::Parts) -> Outcome {
    let course = match course_context(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let id = where_param(&raw_id);
    let pool = call.ctx.app.db.default_pool();
    // `where(id:).first`; `authorized_action(nil, ...)` is a 401 logged out
    // and raises `NoMethodError` (500 and an ErrorReport) for a user
    let Some(export) = db::find_web_zip_export(pool, course.id, id).await? else {
        if call.ctx.login.is_none() {
            return Ok(unauthorized(&call));
        }
        let path_parameters = [
            ("format", "json"),
            ("controller", "web_zip_exports"),
            ("action", "show"),
            ("course_id", raw_course.as_str()),
            ("id", raw_id.as_str()),
        ];
        let meta_headers = format!("o=web_zip_exports;n=show;t=Course;i={};", course.id);
        let raised = api::error_report::Raised {
            class: "NoMethodError",
            message: "undefined method 'grants_any_right?' for nil",
            response_code: 500,
            meta_headers: &meta_headers,
            path_parameters: &path_parameters,
            request_parameters: "{}",
            json: true,
        };
        let report = api::error_report::log(&call.ctx, &parts, &raised, &api::error_report::request_context_id()).await?;
        return Ok(call.enc.render(
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            serde_json::json!({ "errors": [{ "message": "An error occurred.", "error_code": "internal_server_error" }], "error_report_id": report }),
        ));
    };
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    // `EpubExport` `can :read`: its own user, or a course `read_as_admin`
    let can_read = if export.user_id == me {
        true
    } else {
        let scope = GroupScope {
            users: me.map(UserId).into_iter().collect(),
            courses: vec![CourseId(course.id)],
            ..Default::default()
        };
        let mut perm = Perm::load(&call, &scope).await?;
        perm.ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], me.map(UserId), "read_as_admin")).await?
    };
    if !can_read {
        return Ok(unauthorized(&call));
    }
    Ok(call.json(web_zip_json(&call, &export).await?))
}
