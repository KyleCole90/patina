//! Route group `modules`:
//! - `context_modules` (web JSON/HTML/redirect actions)
//! - `context_modules_api` (`/api/v1/courses/:course_id/modules*`)
//! - `context_module_items_api` (`/api/v1/courses/:course_id/modules/:module_id/items*`, `module_item_sequence`, `module_item_redirect`)
//! - `module_assignment_overrides` (`/api/v1/courses/:course_id/modules/:context_module_id/assignment_overrides*`)
//! - `conditional_release/rules` & `conditional_release/stats` (`/api/v1/courses/:course_id/mastery_paths/*`)

mod add_item;
pub(crate) use add_item::tool_from_url_simple;
mod api_items;
pub(crate) use api_items::sequence_items_by_asset_id;
mod api_items_writes;
mod api_modules;
mod api_modules_writes;
pub(crate) mod duplicate_content;
mod assignment_info;
mod course_paces;
mod html_fragments;
mod html_views;
mod item_tail;
mod mastery_paths;
pub(crate) mod module_action;
mod overrides_and_rules;
pub(crate) mod progression;
mod update_item;
mod web_actions;
mod web_writes;

use std::collections::HashSet;
use std::sync::OnceLock;

use axum::Router;
use axum::extract::Request;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use canvas_core::id::GlobalId;
use canvas_db::feature_flags::ContextRef;
use canvas_db::modules_rows::{self as mdb, ContextModuleRow, CourseRow, ProgressionRow};
use canvas_flags::{Env, Target};
use canvas_policy::coursework_facts::{self, CourseworkScope};
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::{Facts, Settings};
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::modules_facts;
use canvas_policy::Policy;
use canvas_serializers::Unported;
use chrono::NaiveDateTime;

use super::ported;
use crate::api::{ApiError, Call, Fallback, Params};
use crate::page::english_only;
use crate::policy_flags::PolicyFlags;
use crate::{AppState, Source};

/// `HostUrl.default_host`: `X-Canvas-Test-Host` in test mode, else `localhost`.
pub(crate) fn default_host(ctx: &crate::ctx::Ctx) -> Option<String> {
    Some(ctx.test_host.clone().unwrap_or_else(|| "localhost".to_string()))
}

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

pub(crate) fn accept_header(req: &Request) -> Option<String> {
    req.headers()
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
}

pub(crate) fn wants_json(accept: Option<&str>) -> bool {
    let Some(a) = accept else { return false };
    let first = a.split(',').next().unwrap_or("").trim();
    first.contains("application/json") || first.contains("+json")
}

pub(crate) fn parse_id(raw: &str, what: &'static str) -> Result<i64, Fallback> {
    let clean = raw.strip_suffix(".json").unwrap_or(raw);
    let Some(id) = GlobalId::parse(clean) else {
        return Err(Fallback(what));
    };
    if id.shard() != 0 {
        return Err(Fallback("cross-shard id"));
    }
    Ok(id.0)
}

pub(crate) fn map_unported(Unported(why): Unported) -> Fallback {
    Fallback(why)
}

pub(crate) async fn find_course(
    call: &Call,
    raw: &str,
) -> Result<Result<CourseRow, Response>, Fallback> {
    // `get_context`'s `api_find(Course.active, params[:course_id])`
    let Some(id) = crate::api::find::course_id(call, raw.strip_suffix(".json").unwrap_or(raw)).await? else {
        return Ok(Err(call.error(ApiError::NotFound)));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(course) = mdb::find_course(pool, id).await? else {
        return Ok(Err(call.error(ApiError::NotFound)));
    };
    if course.workflow_state == "deleted" {
        let token = call
            .ctx
            .login
            .as_ref()
            .is_some_and(|l| matches!(l.source, Source::Token(_)));
        return if token {
            Err(Fallback("deleted course with a token"))
        } else {
            Ok(Err(call.error(ApiError::NotFound)))
        };
    }
    Ok(Ok(course))
}

pub(crate) async fn check_english(
    call: &Call,
    accept_language: Option<&str>,
    course: Option<&CourseRow>,
) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let root = canvas_db::serializer_rows::accounts_with_chain(
        pool,
        &[call.ctx.domain_root_account.id],
    )
    .await?;
    if root.iter().any(|a| a.default_locale.is_some()) {
        return Err(Fallback("root account locale"));
    }
    if let Some(c) = course {
        if c.locale.is_some() {
            return Err(Fallback("course locale"));
        }
        if canvas_db::serializer_rows::accounts_with_chain(pool, &[c.account_id])
            .await?
            .iter()
            .any(|a| a.default_locale.is_some())
        {
            return Err(Fallback("account locale"));
        }
    }
    let Some(login) = &call.ctx.login else {
        english_only(accept_language, None)?;
        return Ok(());
    };
    let id = login.user.id;
    let user = canvas_db::users::profile(pool, id)
        .await?
        .ok_or(Fallback("user row"))?;
    if user.locale.is_some() {
        return Err(Fallback("user locale"));
    }
    if english_only(accept_language, user.browser_locale.as_deref())?
        // write-safety: Rails' rerun finds browser_locale already set
        && !canvas_db::users::set_browser_locale(pool, id, "en", call.ctx.clock.now_naive())
            .await?
    {
        return Err(Fallback("browser_locale save with callbacks"));
    }
    Ok(())
}

pub(crate) fn require_user(call: &Call) -> Result<Option<Response>, Fallback> {
    match &call.ctx.login {
        None => Ok(Some(call.error(ApiError::Unauthenticated))),
        Some(l) if l.pseudonym.is_none() => Err(Fallback("require_user without a pseudonym")),
        Some(_) => Ok(None),
    }
}

pub(crate) fn require_web_user(call: &Call) -> Result<(), Fallback> {
    match &call.ctx.login {
        None => Err(Fallback("web require_user redirect")),
        Some(l) if l.pseudonym.is_none() => Err(Fallback("require_user without a pseudonym")),
        Some(_) => Ok(()),
    }
}

pub(crate) fn unauthorized(call: &Call) -> Response {
    let mut res = call.error(if call.ctx.login.is_some() {
        ApiError::Unauthorized
    } else {
        ApiError::Unauthenticated
    });
    let h = res.headers_mut();
    h.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

/// [`web_unauthorized`] in course `course_id`: HTML gets the 401 page.
pub(crate) fn web_unauthorized_in(call: &Call, json_format: bool, course_id: i64) -> Result<Response, Fallback> {
    if !json_format {
        let at = crate::page::error_pages::ErrorAt::new("Course", course_id, Some("modules"));
        return Err(Fallback::unauthorized_at(at));
    }
    web_unauthorized(call, true)
}

pub(crate) fn web_unauthorized(call: &Call, json_format: bool) -> Result<Response, Fallback> {
    if !json_format {
        return Err(Fallback("web unauthorized response"));
    }
    let mut res = unauthorized(call);
    res.headers_mut().remove(header::WWW_AUTHENTICATE);
    Ok(res)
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

pub(crate) fn redirect_302(loc: &str, web_headers: bool) -> Result<Response, Fallback> {
    let _ = HeaderValue::from_str(loc).map_err(|_| Fallback("invalid redirect header"))?;
    let mut res = crate::redirect::found(loc);
    let h = res.headers_mut();
    if web_headers {
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        h.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    } else {
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    }
    Ok(res)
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
    call.ctx
        .login
        .as_ref()
        .is_some_and(|l| matches!(l.source, Source::Token(_)))
}

/// Checks `ContextModuleProgression#outdated?` without mutating DB.
pub(crate) fn progression_is_outdated(
    prog: &ProgressionRow,
    cm: &ContextModuleRow,
    now: NaiveDateTime,
) -> bool {
    if prog.current == Some(true) {
        if let Some(ev) = prog.evaluated_at {
            if ev < cm.updated_at {
                return true;
            }
            match cm.unlock_at {
                None => return false,
                Some(u) if u > now => return false,
                Some(u) => return ev < u,
            }
        }
    }
    true
}

/// Policy evaluator with base + group + coursework + modules facts.
pub(crate) struct ModPerm<'a> {
    pub facts: Facts,
    pub flags: PolicyFlags<'a>,
    pub env: Env<'a>,
    pub now: NaiveDateTime,
}

impl<'a> ModPerm<'a> {
    pub async fn load(
        call: &'a Call,
        scope: GroupScope,
        cw: Option<&CourseworkScope>,
        module_ids: &[i64],
        tag_ids: &[i64],
    ) -> Result<ModPerm<'a>, Fallback> {
        Self::load_ctx(&call.ctx, scope, cw, module_ids, tag_ids).await
    }

    /// [`ModPerm::load`] for handlers that hold a [`crate::ctx::Ctx`] but no `Call` (pages).
    pub async fn load_ctx(
        ctx: &'a crate::ctx::Ctx,
        scope: GroupScope,
        cw: Option<&CourseworkScope>,
        module_ids: &[i64],
        tag_ids: &[i64],
    ) -> Result<ModPerm<'a>, Fallback> {
        Self::load_env(&ctx.app, &ctx.clock, ctx.domain_root_account.id, scope, cw, module_ids, tag_ids).await
    }

    /// [`ModPerm::load`] from the app, clock and domain root account alone (no request
    /// `Ctx`: LTI service calls).
    pub async fn load_env(
        app: &'a crate::AppState,
        clock: &crate::ctx::Clock,
        domain_root_account_id: i64,
        mut scope: GroupScope,
        cw: Option<&CourseworkScope>,
        module_ids: &[i64],
        tag_ids: &[i64],
    ) -> Result<ModPerm<'a>, Fallback> {
        let pool = app.db.default_pool();
        let site_admin = canvas_db::accounts::special(pool, "site_admin")
            .await?
            .ok_or(Fallback("no site admin"))?
            .id;
        scope
            .accounts
            .extend([AccountId(site_admin), AccountId(domain_root_account_id)]);
        let mut facts = load_groups(pool, &scope).await?;
        if let Some(cw_scope) = cw {
            coursework_facts::load(pool, &mut facts, cw_scope).await?;
        }
        modules_facts::load_into(pool, &mut facts, module_ids, tag_ids).await?;
        Ok(ModPerm {
            facts,
            flags: PolicyFlags::new(&app.flags),
            env: Env {
                pool,
                registry: &app.flags,
                site_admin_id: Some(site_admin),
                domain_root_account_id: Some(domain_root_account_id),
                local: app.test_mode,
            },
            now: clock.now_naive(),
        })
    }

    pub async fn ask<T>(&mut self, mut ask: impl FnMut(&Policy) -> T) -> Result<T, Fallback> {
        let (facts, now) = (&self.facts, self.now);
        Ok(self
            .flags
            .settle(&self.env, |features| ask(&Policy::new(facts, features, now)))
            .await?)
    }

    pub async fn account_feature_enabled(
        &self,
        account_id: i64,
        flag: &str,
    ) -> Result<bool, Fallback> {
        let Some(t) = Target::load(&self.env, ContextRef::Account(account_id)).await? else {
            return Ok(false);
        };
        Ok(self.env.feature_enabled(&t, flag).await?)
    }

    pub async fn course_feature_enabled(
        &self,
        course_id: i64,
        flag: &str,
    ) -> Result<bool, Fallback> {
        let Some(t) = Target::load(&self.env, ContextRef::Course(course_id)).await? else {
            return Ok(false);
        };
        Ok(self.env.feature_enabled(&t, flag).await?)
    }
}

/// Evaluates `DifferentiableAssignment.teacher_or_public_user?(user, course)` and returns
/// `None` if no DA filtering applies, or `Some(user_ids)` to filter by.
pub(crate) async fn da_filter_user_ids(
    pool: &canvas_db::PgPool,
    perm: &mut ModPerm<'_>,
    course: &CourseRow,
    user_id: Option<i64>,
    is_teacher_hint: bool,
) -> Result<Option<Vec<i64>>, Fallback> {
    if is_teacher_hint {
        return Ok(None);
    }
    let Some(uid) = user_id else {
        return Ok(None);
    };
    if !mdb::course_includes_user(pool, course.id, uid).await? {
        return Ok(None);
    }
    let cid = CourseId(course.id);
    let me = Some(UserId(uid));
    let has_admin_perm = perm
        .ask(|p| {
            let c = &p.facts.courses[&cid];
            [
                "read_as_admin",
                "manage_grades",
                "manage_assignments_add",
                "manage_assignments_edit",
                "manage_assignments_delete",
                "manage_course_content_add",
                "manage_course_content_edit",
                "manage_course_content_delete",
            ]
            .iter()
            .any(|r| p.grants(c, me, r))
        })
        .await?;
    if has_admin_perm {
        return Ok(None);
    }
    let is_observer = mdb::course_user_has_been_observer(pool, course.id, uid).await?;
    if !is_observer {
        return Ok(Some(vec![uid]));
    }
    let observed = mdb::observed_student_ids(pool, course.id, uid).await?;
    if observed.is_empty() {
        return Ok(None);
    }
    let mut ids = vec![uid];
    ids.extend(observed);
    Ok(Some(ids))
}

/// Returns modules visible to `user_id` (`Course#modules_visible_to(user)`).
pub(crate) async fn modules_visible_to(
    pool: &canvas_db::PgPool,
    perm: &mut ModPerm<'_>,
    course: &CourseRow,
    user_id: Option<i64>,
) -> Result<Vec<ContextModuleRow>, Fallback> {
    let cid = CourseId(course.id);
    let me = user_id.map(UserId);
    let (view_unpub, read_as_admin) = perm
        .ask(|p| {
            let c = &p.facts.courses[&cid];
            (
                p.grants(c, me, "view_unpublished_items"),
                p.grants(c, me, "read_as_admin"),
            )
        })
        .await?;

    let mut mods = mdb::course_modules(pool, course.id, view_unpub).await?;

    // Differentiated assignment module filtering
    if let Some(da_users) = da_filter_user_ids(pool, perm, course, user_id, false).await? {
        let active_ov_mods = mdb::active_module_override_ids_for_course(pool, course.id).await?;
        if !active_ov_mods.is_empty() {
            let vis = mdb::visible_module_ids_for_students(pool, course.id, &da_users).await?;
            mods.retain(|m| vis.contains(&m.id));
        }
    }

    // `modules_student_module_selection` filter
    if !read_as_admin
        && perm
            .account_feature_enabled(course.account_id, "modules_student_module_selection")
            .await?
    {
        let settings = Settings::parse(course.settings.as_deref());
        if let Some(show_id) = settings.word("show_student_only_module_id") {
            if !show_id.is_empty() && show_id != "0" {
                if let Ok(target_id) = show_id.parse::<i64>() {
                    mods.retain(|m| m.id == target_id);
                } else {
                    mods.clear();
                }
            }
        }
    }

    Ok(mods)
}

/// Returns visible module items (`Course#module_items_visible_to(user)`).
pub(crate) async fn module_items_visible_to(
    pool: &canvas_db::PgPool,
    perm: &mut ModPerm<'_>,
    course: &CourseRow,
    user_id: Option<i64>,
) -> Result<Vec<mdb::ContentTagRow>, Fallback> {
    let cid = CourseId(course.id);
    let me = user_id.map(UserId);
    let view_unpub = perm
        .ask(|p| p.grants(&p.facts.courses[&cid], me, "view_unpublished_items"))
        .await?;
    let mut tags = mdb::course_context_module_tags(pool, course.id, view_unpub).await?;
    if let Some(da_users) = da_filter_user_ids(pool, perm, course, user_id, view_unpub).await? {
        progression::filter_tags_for_da(pool, course.id, &da_users, &mut tags, true).await?;
    }
    Ok(tags)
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
        let sid = parse_id(raw_sid, "non-numeric student_id")?;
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
    if overridden {
        return Err(Fallback("public horizon overridden_course_visibility"));
    }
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
    call.ctx
        .app
        .encryption_keys
        .first()
        .map(String::as_str)
        .ok_or(Fallback("encryption_key missing"))
}

pub(crate) fn jwt_encryption_key() -> Result<&'static str, Fallback> {
    static KEY: OnceLock<Option<String>> = OnceLock::new();
    let opt = KEY.get_or_init(|| {
        let root = std::env::var("CANVAS_ROOT").unwrap_or_else(|_| ".".into());
        let path = std::path::Path::new(&root).join("config/security.yml");
        let text = std::fs::read_to_string(path).ok()?;
        let mut in_keys = false;
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("jwt_encryption_keys:") {
                in_keys = true;
                continue;
            }
            if in_keys {
                if let Some(rest) = trimmed.strip_prefix("- ") {
                    let k = rest.trim().trim_matches('\'').trim_matches('"');
                    if k.len() == 64 {
                        return Some(k.to_string());
                    }
                } else if !trimmed.is_empty() && !trimmed.starts_with('#') {
                    in_keys = false;
                }
            }
        }
        None
    });
    opt.as_deref().ok_or(Fallback("jwt_encryption_key missing"))
}

/// `ConditionalRelease::Service.enabled_in_context?(course)` -> `course.conditional_release?`
/// (`add_setting :conditional_release, default: false, boolean: true, inherited: true`).
pub(crate) async fn course_conditional_release_enabled(
    perm: &mut ModPerm<'_>,
    course: &CourseRow,
) -> Result<bool, Fallback> {
    let acc_id = AccountId(course.account_id);
    let (acc_val, locked) = perm
        .ask(|p| p.inherited_setting(acc_id, "conditional_release", false))
        .await?;
    if locked {
        return Ok(acc_val);
    }
    let cs = Settings::parse(course.settings.as_deref());
    Ok(match cs.get("conditional_release") {
        None => acc_val,
        Some(_) => cs.truthy("conditional_release"),
    })
}

pub(crate) fn course_has_course_paces_setting(course: &CourseRow) -> bool {
    Settings::parse(course.settings.as_deref()).truthy("enable_course_paces")
}

pub(crate) fn unique_i64(ids: impl IntoIterator<Item = i64>) -> Vec<i64> {
    let mut seen = HashSet::new();
    ids.into_iter().filter(|x| seen.insert(*x)).collect()
}
