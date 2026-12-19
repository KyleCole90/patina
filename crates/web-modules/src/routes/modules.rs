//! Route group `modules`:
//! - `context_modules` (web JSON/HTML/redirect actions)
//! - `context_modules_api` (`/api/v1/courses/:course_id/modules*`)
//! - `context_module_items_api` (`/api/v1/courses/:course_id/modules/:module_id/items*`, `module_item_sequence`, `module_item_redirect`)
//! - `module_assignment_overrides` (`/api/v1/courses/:course_id/modules/:context_module_id/assignment_overrides*`)
//! - `conditional_release/rules` & `conditional_release/stats` (`/api/v1/courses/:course_id/mastery_paths/*`)

pub use canvas_web_core::routes::modules::*;
mod add_item;
mod api_items;
pub(crate) use course_paces::deletes_need_rails;
mod api_items_writes;
mod api_modules;
mod api_modules_writes;
pub(crate) mod duplicate_content;
mod assignment_info;
mod course_paces;
mod html_fragments;
pub(crate) mod html_views;
mod item_tail;
mod mastery_paths;
pub use mastery_paths::handle_grade_change;
pub(crate) mod module_action;
mod overrides_and_rules;
pub(crate) mod progression;
mod publication;
mod update_item;
pub(crate) mod redirect_lock;
mod web_actions;
mod slm;
mod web_writes;

use axum::Router;
use axum::extract::Request;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use canvas_db::modules_rows as mdb;
use canvas_db::modules_rows::CourseRow;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};

use super::ported;
use crate::api::{ApiError, Call, Fallback, Params};
use crate::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        // --- ContextModulesController (web / AJAX JSON / redirects) ---
        .route(
            "/courses/{course_id}/modules/items/assignment_info",
            ported(get(assignment_info::assignment_info)),
        )
        .route(
            "/courses/{course_id}/modules/items/assignment_info.json",
            ported(get(assignment_info::assignment_info)),
        )
        .route(
            "/courses/{course_id}/modules/items/estimated_duration_info",
            ported(get(assignment_info::estimated_duration_info)),
        )
        .route(
            "/courses/{course_id}/modules/items/master_course_info",
            ported(get(assignment_info::master_course_info)),
        )
        .route(
            "/courses/{course_id}/modules/progressions",
            ported(get(web_actions::progressions)),
        )
        .route(
            "/courses/{course_id}/modules/progressions.json",
            ported(get(web_actions::progressions_json)),
        )
        .route(
            "/courses/{course_id}/modules/bulk_items_html",
            ported(get(html_views::bulk_items_html)),
        )
        .route(
            "/courses/{course_id}/modules/reorder",
            ported(post(web_actions::reorder_modules)),
        )
        .route(
            "/courses/{course_id}/collapse_all_modules",
            ported(post(web_actions::toggle_collapse_all)),
        )
        .route(
            "/courses/{course_id}/modules/items/{id}",
            ported(
                get(web_actions::item_redirect)
                    .post(web_actions::item_post)
                    .put(web_actions::update_item)
                    .delete(web_actions::remove_item),
            ),
        )
        .route(
            "/courses/{course_id}/modules/items/{id}/choose",
            ported(get(item_tail::choose_mastery_path)),
        )
        .route(
            "/courses/{course_id}/modules/items/{id}/edit_mastery_paths",
            ported(get(item_tail::item_redirect_mastery_paths)),
        )
        .route(
            "/courses/{course_id}/modules/items/sequence/{id}",
            ported(get(item_tail::item_details)),
        )
        .route(
            "/courses/{course_id}/modules",
            ported(get(html_views::index).post(web_actions::create_module)),
        )
        .route(
            "/courses/{course_id}/modules/",
            ported(get(html_views::index).post(web_actions::create_module)),
        )
        .route(
            "/courses/{course_id}/modules/{module_id}",
            ported(
                get(web_actions::show_module)
                    .post(web_actions::module_post)
                    .put(web_actions::update_module)
                    .patch(web_actions::update_module)
                    .delete(web_actions::destroy_module),
            ),
        )
        .route(
            "/courses/{course_id}/modules/{module_id}/collapse",
            ported(post(web_actions::toggle_collapse)),
        )
        .route(
            "/courses/{course_id}/modules/{module_id}/items",
            ported(post(web_actions::add_item)),
        )
        .route(
            "/courses/{course_id}/modules/{module_id}/reorder",
            ported(post(web_actions::reorder_items)),
        )
        .route(
            "/courses/{course_id}/modules/{module_id}/items_html",
            ported(get(html_views::items_html)),
        )
        .route(
            "/courses/{course_id}/modules/{module_id}/module_html",
            ported(get(html_views::module_html)),
        )
        .route(
            "/courses/{course_id}/modules/{module_id}/prerequisites/{code}",
            ported(get(assignment_info::prerequisites_needing_finishing)),
        )
        .route(
            "/courses/{course_id}/modules/{module_id}/items/first",
            ported(get(web_actions::module_redirect_first)),
        )
        .route(
            "/courses/{course_id}/modules/{module_id}/items/last",
            ported(get(web_actions::module_redirect_last)),
        )
        // --- ContextModulesApiController (/api/v1/courses/:course_id/modules*) ---
        .route(
            "/api/v1/courses/{course_id}/modules",
            ported(
                get(api_modules::index)
                    .post(api_modules::create)
                    .put(api_modules::batch_update),
            ),
        )
        .route(
            "/api/v1/courses/{course_id}/modules.json",
            ported(
                get(api_modules::index)
                    .post(api_modules::create)
                    .put(api_modules::batch_update),
            ),
        )
        .route(
            "/api/v1/courses/{course_id}/modules/{module_id}",
            ported(
                get(api_modules::show)
                    .put(api_modules::update)
                    .delete(api_modules::destroy),
            ),
        )
        .route(
            "/api/v1/courses/{course_id}/modules/{module_id}/duplicate",
            ported(post(api_modules::duplicate)),
        )
        .route(
            "/api/v1/courses/{course_id}/modules/{module_id}/relock",
            ported(put(api_modules::relock)),
        )
        // --- ContextModuleItemsApiController ---
        .route(
            "/api/v1/courses/{course_id}/module_item_sequence",
            ported(get(api_items::item_sequence)),
        )
        .route(
            "/api/v1/courses/{course_id}/module_item_sequence.json",
            ported(get(api_items::item_sequence)),
        )
        .route(
            "/api/v1/courses/{course_id}/module_item_redirect/{id}",
            ported(get(api_items::redirect)),
        )
        .route(
            "/courses/{course_id}/module_item_redirect/{id}",
            ported(get(api_items::redirect)),
        )
        .route(
            "/api/v1/courses/{course_id}/modules/items/{id}/duplicate",
            ported(post(api_items::duplicate)),
        )
        .route(
            "/api/v1/courses/{course_id}/modules/{module_id}/items",
            ported(get(api_items::index).post(api_items::create)),
        )
        .route(
            "/api/v1/courses/{course_id}/modules/{module_id}/items.json",
            ported(get(api_items::index).post(api_items::create)),
        )
        .route(
            "/api/v1/courses/{course_id}/modules/{module_id}/items/{id}",
            ported(
                get(api_items::show)
                    .put(api_items::update)
                    .delete(api_items::destroy),
            ),
        )
        .route(
            "/api/v1/courses/{course_id}/modules/{module_id}/items/{id}/done",
            ported(
                put(api_items::mark_as_done)
                    .delete(api_items::mark_as_not_done)
                    .post(api_items::done_method_override),
            ),
        )
        .route(
            "/api/v1/courses/{course_id}/modules/{module_id}/items/{id}/mark_read",
            ported(post(api_items::mark_item_read)),
        )
        .route(
            "/api/v1/courses/{course_id}/modules/{module_id}/items/{id}/select_mastery_path",
            ported(post(api_items::select_mastery_path)),
        )
        // --- ModuleAssignmentOverridesController ---
        .route(
            "/api/v1/courses/{course_id}/modules/{module_id}/assignment_overrides",
            ported(
                get(overrides_and_rules::overrides_index)
                    .put(overrides_and_rules::overrides_bulk_update),
            ),
        )
        .route(
            "/api/v1/courses/{course_id}/modules/{module_id}/assignment_overrides.json",
            ported(
                get(overrides_and_rules::overrides_index)
                    .put(overrides_and_rules::overrides_bulk_update),
            ),
        )
        .route(
            "/api/v1/courses/{course_id}/modules/{module_id}/assignment_overrides/convert_tag_overrides",
            ported(put(overrides_and_rules::convert_tag_overrides)),
        )
        // --- ConditionalRelease (Mastery Paths) ---
        .route(
            "/api/v1/courses/{course_id}/mastery_paths/rules",
            ported(
                get(overrides_and_rules::rules_index).post(overrides_and_rules::rules_create),
            ),
        )
        .route(
            "/api/v1/courses/{course_id}/mastery_paths/rules/{id}",
            ported(
                get(overrides_and_rules::rules_show)
                    .put(overrides_and_rules::rules_update)
                    .delete(overrides_and_rules::rules_destroy),
            ),
        )
        .route(
            "/api/v1/courses/{course_id}/mastery_paths/stats/students_per_range",
            ported(get(overrides_and_rules::stats_students_per_range)),
        )
        .route(
            "/api/v1/courses/{course_id}/mastery_paths/stats/student_details",
            ported(get(overrides_and_rules::stats_student_details)),
        )
}

pub(crate) type Outcome = Result<Response, Fallback>;

pub(crate) fn accept_language(req: &Request) -> Option<String> {
    req.headers()
        .get("accept-language")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
}

/// The `Accept` Rails negotiates with ([`crate::api::format::negotiated_accept`]).
pub(crate) fn accept_header(req: &Request) -> Option<String> {
    crate::api::format::negotiated_accept(req.headers()).map(str::to_string)
}

pub(crate) fn parse_id(raw: &str) -> Result<i64, Fallback> {
    let clean = raw.strip_suffix(".json").unwrap_or(raw);
    Ok(crate::api::find::find_id(clean)?.unwrap_or(crate::api::find::NO_ROW))
}

pub(crate) async fn check_english(
    call: &Call,
    _accept_language: Option<&str>,
    course: Option<&CourseRow>,
) -> Result<(), Fallback> {
    use crate::api::locale::Context;
    let context = course.map_or(Context::None, |c| Context::Course(c.locale.as_deref(), c.account_id));
    crate::api::locale::english(&call.ctx, context).await
}

pub(crate) fn require_user(call: &Call) -> Result<Option<Response>, Fallback> {
    match &call.ctx.login {
        None => Ok(Some(crate::session_sync::Filters::Halted.mark(call.error(ApiError::Unauthenticated)))),
        Some(l) if l.pseudonym.is_none() => Err(Fallback::LOGIN_REQUIRED),
        Some(_) => Ok(None),
    }
}

pub(crate) fn require_web_user(call: &Call) -> Result<(), Fallback> {
    match &call.ctx.login {
        None => Err(Fallback::LOGIN_REQUIRED),
        Some(l) if l.pseudonym.is_none() => Err(Fallback::LOGIN_REQUIRED),
        Some(_) => Ok(()),
    }
}

/// [`web_unauthorized`] in course `course_id`: HTML gets the 401 page.
pub(crate) fn web_unauthorized_in(call: &Call, json_format: bool, course_id: i64) -> Result<Response, Fallback> {
    if !json_format {
        let at = crate::page::error_pages::ErrorAt::new("Course", course_id, Some("modules"));
        return Err(Fallback::unauthorized_at(at));
    }
    web_unauthorized(call, true)
}

/// `render status: :not_found, template: "shared/errors/404_message"` in
/// the course's modules tab, under the "Modules" crumb.
pub(crate) fn not_found_message(course_id: i64) -> Fallback {
    use crate::page::error_pages::{ErrorAt, ErrorCrumb};
    Fallback::not_found_message_at(ErrorAt { crumb: Some(ErrorCrumb::MODULES), ..ErrorAt::new("Course", course_id, Some("modules")) })
}

pub(crate) fn web_json(call: &Call, value: serde_json::Value) -> Response {
    let mut res = call.json(value);
    let h = res.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    res
}

pub(crate) fn web_status_json(
    call: &Call,
    status: StatusCode,
    value: serde_json::Value,
) -> Response {
    let mut res = call.enc.render(status, value);
    let h = res.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    res
}

pub(crate) fn bad_request_msg(call: &Call, msg: &str) -> Response {
    call.enc
        .render(StatusCode::BAD_REQUEST, serde_json::json!({ "message": msg }))
}

pub(crate) fn bad_request_err(call: &Call, msg: &str) -> Response {
    call.enc
        .render(StatusCode::BAD_REQUEST, serde_json::json!({ "error": msg }))
}

pub(crate) fn not_found_msg(call: &Call, msg: &str) -> Response {
    call.enc
        .render(StatusCode::NOT_FOUND, serde_json::json!({ "message": msg }))
}

pub(crate) fn no_content() -> Response {
    StatusCode::NO_CONTENT.into_response()
}

pub(crate) fn ruby_array(params: &Params, key: &str) -> Vec<String> {
    let list = params.list(key);
    if !list.is_empty() {
        return list.into_iter().map(str::to_string).collect();
    }
    if let Some(v) = params.get(key) {
        if !v.is_empty() {
            return vec![v.to_string()];
        }
    }
    vec![]
}

pub(crate) fn is_token_request(call: &Call) -> bool {
    call.token_request()
}

/// Implements `ContextModulesApiController#find_student` / `ContextModuleItemsApiController#find_student`.
/// Returns `Ok(Ok(Some(student_id)))`, `Ok(Ok(None))` (no student), or `Ok(Err(401/403 response))`.
pub(crate) async fn find_student(
    call: &Call,
    perm: &mut ModPerm<'_>,
    course: &CourseRow,
) -> Result<Result<Option<i64>, Response>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    if let Some(raw_sid) = call.params.get("student_id") {
        let sid = crate::api::find::where_id(raw_sid).unwrap_or(crate::api::find::NO_ROW);
        let enr_ids = mdb::student_enrollment_ids_for_user(pool, course.id, sid).await?;
        if enr_ids.is_empty() {
            return Ok(Err(unauthorized(call)));
        }
        // Load enrollment facts for read_grades check
        let scope = GroupScope {
            users: me.into_iter().chain([sid]).map(UserId).collect(),
            courses: vec![CourseId(course.id)],
            enrollments: enr_ids.clone(),
            ..Default::default()
        };
        let mut eperm = ModPerm::load(call, scope, None, &[], &[]).await?;
        let allowed = eperm
            .ask(|p| {
                enr_ids.iter().any(|eid| {
                    p.facts
                        .group_facts
                        .enrollments
                        .get(eid)
                        .is_some_and(|e| p.grants(e, me.map(UserId), "read_grades"))
                })
            })
            .await?;
        if !allowed {
            return Ok(Err(unauthorized(call)));
        }
        return Ok(Ok(Some(sid)));
    }
    let cid = CourseId(course.id);
    let is_student = perm
        .ask(|p| p.grants(&p.facts.courses[&cid], me.map(UserId), "participate_as_student"))
        .await?;
    Ok(Ok(if is_student { me } else { None }))
}

/// `HorizonMode#public_horizon_course?`: a horizon course that is public and available,
/// where `allow_public_horizon_access` lets anonymous requests through.
pub(crate) async fn public_horizon_course(call: &Call, course: &CourseRow) -> Result<bool, Fallback> {
    if course.horizon_course != Some(true) || course.workflow_state != "available" {
        return Ok(false);
    }
    let (is_public, overridden) = mdb::course_is_public(call.ctx.app.db.default_pool(), course.id).await?;
    let is_public = if overridden {
        let settings = canvas_policy::facts::Settings::parse(course.settings.as_deref());
        match settings.str("overridden_course_visibility").filter(|s| !s.is_empty()) {
            Some(v) => v == "public",
            None => is_public,
        }
    } else {
        is_public
    };
    if !is_public {
        return Ok(false);
    }
    let scope = GroupScope {
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let perm = ModPerm::load(call, scope, None, &[], &[]).await?;
    is_horizon_course(&perm, course).await
}

/// `Course#horizon_course?`
pub(crate) async fn is_horizon_course(
    perm: &ModPerm<'_>,
    course: &CourseRow,
) -> Result<bool, Fallback> {
    if course.horizon_course != Some(true) {
        return Ok(false);
    }
    perm.account_feature_enabled(course.root_account_id, "horizon_course_setting")
        .await
}

pub(crate) fn encryption_key(call: &Call) -> Result<&str, Fallback> {
    Ok(call.ctx.app.encryption_keys.current())
}

pub use api_modules::{batch_update_one, update_downstreams};

pub use api_items_writes::publish_scheduled;
