//! `ContextModulesController` HTML views:
//! - `GET /courses/:course_id/modules` (`index` — V2 React shell + Classic ERB)
//! - `GET /courses/:course_id/modules/progressions` (`progressions` HTML)
//! - `GET /courses/:course_id/modules/:module_id/items_html` (`items_html`)
//! - `GET /courses/:course_id/modules/bulk_items_html` (`bulk_items_html`)
//! - `GET /courses/:course_id/modules/:module_id/module_html` (`module_html`)

pub use canvas_web_core::routes::modules::html_views::*;
use crate::routes::auth::login_redirect;
use std::collections::{HashMap, HashSet};

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use canvas_db::feature_flags::ContextRef;
use canvas_db::modules_html_rows as mhdb;
use canvas_db::modules_rows as mdb;
use canvas_db::page_env_store as pedb;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};
use serde_json::{Map, Value, json};

use super::html_fragments::{FragmentCtx, load_fragment_data, load_visible_tags_by_module, render_context_module_next, render_items_html};
use super::{ModPerm, Outcome, accept_language, check_english, find_course, modules_visible_to, parse_id, require_web_user, ruby_array, web_json, web_status_json, web_unauthorized_in};
use crate::AppState;
use crate::api::{self, Call, Fallback, Page as ApiPage};
use crate::page::env_helpers::{account_inherited_bool, course_inherited_bool};
use crate::page::nav::Crumb;
use crate::page;
use crate::page::{CourseShell, LoadOpts, Page, Req, Shell};

mod tool_item;
pub(super) use tool_item::external_tool_item_page;

const PROGRESSIONS_RIGHTS: &[&str] = &["read", "read_as_admin", "view_all_grades", "use_student_view"];

pub(super) async fn index(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let cookie_header = req
        .headers()
        .get(axum::http::header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let headers = req.headers().clone();
    page::serve(app, req, move |r| index_page(r, course, cookie_header, headers)).await
}

pub(super) async fn progressions_html(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let cookie = req
        .headers()
        .get(header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    page::serve(app, req, move |r| progressions_page(r, course, cookie)).await
}

pub(super) async fn items_html(
    State(app): State<AppState>,
    Path((course, module_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        items_html_action(call, course, module_id, lang)
    })
    .await
}

pub(super) async fn bulk_items_html(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| bulk_items_html_action(call, course, lang)).await
}

pub(super) async fn module_html(
    State(app): State<AppState>,
    Path((course, module_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        module_html_action(call, course, module_id, lang)
    })
    .await
}

fn html_fragment_response(body: String, link_header: Option<String>) -> Response {
    let mut res = (StatusCode::OK, body).into_response();
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    if let Some(link) = link_header {
        if let Ok(v) = HeaderValue::from_str(&link) {
            h.insert(header::LINK, v);
        }
    }
    res
}

// ============================================================================
// GET /courses/:course_id/modules/progressions (HTML view — 19 reqs)
// ============================================================================

async fn progressions_page(mut req: Req, raw_course: String, cookie: Option<String>) -> Result<Response, Fallback> {
    let cid = crate::api::find::course_id_in(&req.ctx, &raw_course)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    req.ctx.localized = true;
    let shell = if req.ctx.login.is_some() {
        Shell::load_k5(&req).await?
    } else if login_redirect::anon_can_read_course(&req, cid).await? {
        Shell::load_anonymous(&req).await?
    } else {
        return login_redirect::unauthorized_to_login(&req, cookie.as_deref()).map(login_redirect::no_cache);
    };
    let pool = req.ctx.app.db.default_pool();
    let ctx = CourseShell::load_k5(&req, &shell, cid, PROGRESSIONS_RIGHTS).await?;
    if !ctx.can("read") {
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new("Course", cid, Some("modules"))));
    }

    let me = shell.user.id;
    let can_view_grades = ctx.can("view_all_grades");
    let course_name = ctx.course.name.clone().unwrap_or_default();

    let mut env = Map::new();
    env.insert("COURSE_ID".into(), json!(cid));
    env.insert("MODULES_URL".into(), json!(format!("/courses/{cid}/modules")));
    env.insert(
        "COURSE_USERS_PATH".into(),
        json!(format!("/courses/{cid}/users")),
    );

    if !can_view_grades {
        // Anonymous visitors have no student or observer enrollments.
        let visible_students = if shell.anonymous {
            vec![]
        } else {
            let visible_ids = mhdb::progressions_visible_student_ids(pool, cid, me).await?;
            serialize_users(&req, &shell, cid, &visible_ids, &[], &[]).await?
        };
        env.insert("RESTRICTED_LIST".into(), json!(true));
        env.insert("VISIBLE_STUDENTS".into(), Value::Array(visible_students));
    }

    let l = shell.locale.as_str();
    let prog_title = crate::i18n::t(
        l,
        "context_modules.progressions.titles.student_progression",
        "Module Progression by Student",
        &[],
    );
    let title = if course_name.is_empty() {
        prog_title
    } else {
        crate::i18n::join_title(l, &[&prog_title, &course_name])
    };
    let page = ctx.page_k5_mode(&shell, Page {
        title: Some(title),
        js_bundles: vec!["context_module_progressions"],
        css_bundles: vec!["context_module_progressions"],
        env,
        crumbs: vec![
            Crumb::link(
                crate::i18n::t(l, "crumbs.modules", "Modules", &[]),
                format!("/courses/{cid}/modules"),
            ),
            Crumb::link(
                crate::i18n::t(
                    l,
                    "context_modules.progressions.titles.student_progress",
                    "Student Progress",
                    &[],
                ),
                format!("/courses/{cid}/modules/progressions"),
            ),
        ],
        active_tab: Some("modules".into()),
        context_in_env: true,
        js_env_from_view: true,
        content: String::new(),
        student_view_button: None,
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

// ============================================================================
// GET /courses/:course_id/modules/:module_id/items_html (313 reqs)
// ============================================================================

async fn items_html_action(
    call: Call,
    raw_course: String,
    raw_module: String,
    lang: Option<String>,
) -> Outcome {
    require_web_user(&call)?;
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    check_english(&call, lang.as_deref(), Some(&course)).await?;
    let module_id = parse_id(&raw_module)?;

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = ModPerm::load(&call, scope, None, &[module_id], &[]).await?;
    if !perm
        .account_feature_enabled(course.account_id, "modules_perf")
        .await?
    {
        return Err(super::not_found_message(course.id));
    }

    let (can_read, is_student, can_view, can_add, can_edit, can_delete, can_direct_share, can_view_grades, can_manage_grades, can_read_as_admin, rqd_extra_admin) =
        eval_fragment_rights(&mut perm, course.id, me).await?;
    if !can_read {
        return web_unauthorized_in(&call, false, course.id);
    }

    let vis_mods = modules_visible_to(pool, &mut perm, &course, me).await?;
    let Some(cm) = vis_mods.iter().find(|m| m.id == module_id) else {
        return Err(super::not_found_message(course.id));
    };

    let (mut by_mod, _) =
        load_visible_tags_by_module(pool, &mut perm, &course, &[cm.id], me, can_read_as_admin)
            .await?;
    let all_items = by_mod.remove(&cm.id).unwrap_or_default();
    let total_items = all_items.len();

    let (page_items, link_header) = if call.params.get("no_pagination").is_none() {
        let p = ApiPage::from_params(&call.params, total_items)
            .ok_or(Fallback::INVALID_PAGE)?;
        let base_url = format!(
            "{}/courses/{}/modules/{}/items_html",
            call.origin, course.id, cm.id
        );
        let link = p.link_header(&base_url, &call.params);
        (p.slice(&all_items).to_vec(), Some(link))
    } else {
        (all_items, None)
    };

    let (fc_holder, data, menu_tools, viewable_mod_ids) = build_fragment_env_from_call(
        &call,
        &mut perm,
        &course,
        me,
        is_student,
        can_view,
        can_add,
        can_edit,
        can_delete,
        can_direct_share,
        can_view_grades,
        can_manage_grades,
        rqd_extra_admin,
        &vis_mods,
        &page_items,
        false,
        vis_mods.len(),
    )
    .await?;
    let fc = fc_holder.as_ctx(&course, &menu_tools, &data, &viewable_mod_ids);
    let html = render_items_html(&fc, cm, &page_items, total_items)?;
    Ok(html_fragment_response(html, link_header))
}

// ============================================================================
// GET /courses/:course_id/modules/bulk_items_html (27 reqs)
// ============================================================================

async fn bulk_items_html_action(
    call: Call,
    raw_course: String,
    lang: Option<String>,
) -> Outcome {
    require_web_user(&call)?;
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    check_english(&call, lang.as_deref(), Some(&course)).await?;

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = ModPerm::load(&call, scope, None, &[], &[]).await?;
    if !perm
        .account_feature_enabled(course.account_id, "modules_perf")
        .await?
    {
        return Err(super::not_found_message(course.id));
    }

    let (can_read, is_student, can_view, can_add, can_edit, can_delete, can_direct_share, can_view_grades, can_manage_grades, can_read_as_admin, rqd_extra_admin) =
        eval_fragment_rights(&mut perm, course.id, me).await?;
    if !can_read {
        return web_unauthorized_in(&call, false, course.id);
    }

    let raw_mod_ids = ruby_array(&call.params, "module_ids");
    if raw_mod_ids.is_empty() {
        return Ok(web_status_json(&call, StatusCode::BAD_REQUEST, json!({})));
    }
    let mut parsed_ids: Vec<(String, i64)> = Vec::with_capacity(raw_mod_ids.len());
    for raw in &raw_mod_ids {
        if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
            return Ok(web_status_json(
                &call,
                StatusCode::BAD_REQUEST,
                json!({ "error": "All module_ids must be numeric" }),
            ));
        }
        if let Ok(id) = raw.parse::<i64>() {
            parsed_ids.push((raw.clone(), id));
        }
    }
    if parsed_ids.len() > 40 {
        return Ok(web_status_json(
            &call,
            StatusCode::BAD_REQUEST,
            json!({ "error": "Cannot request more than 40 modules at once" }),
        ));
    }

    let vis_mods = modules_visible_to(pool, &mut perm, &course, me).await?;
    let vis_by_id: HashMap<i64, &mdb::ContextModuleRow> =
        vis_mods.iter().map(|m| (m.id, m)).collect();
    let target_ids: Vec<i64> = parsed_ids
        .iter()
        .filter_map(|(_, id)| vis_by_id.contains_key(id).then_some(*id))
        .collect();

    let (mut by_mod, _) =
        load_visible_tags_by_module(pool, &mut perm, &course, &target_ids, me, can_read_as_admin)
            .await?;

    let no_pagination = call.params.get("no_pagination").is_some();
    let per_page: usize = if !no_pagination {
        match call.params.get("per_page") {
            Some(raw) => {
                let n: i64 = raw.parse().unwrap_or(0);
                if n == 0 {
                    return Err(Fallback::raised("FloatDomainError", "Infinity".into()));
                }
                if n < 0 {
                    return Err(Fallback::raised(
                        "ArgumentError",
                        "attempt to take negative size".into(),
                    ));
                }
                n as usize
            }
            None => 10,
        }
    } else {
        0
    };

    // Slice items first so FragmentData only preloads metadata for rendered items
    let mut sliced_by_mod: HashMap<i64, (Vec<mdb::ContentTagRow>, usize, Value)> = HashMap::new();
    let mut rendered_tags: Vec<mdb::ContentTagRow> = Vec::new();
    for (_, mid) in &parsed_ids {
        if !vis_by_id.contains_key(mid) || sliced_by_mod.contains_key(mid) {
            continue;
        }
        let mut items = by_mod.remove(mid).unwrap_or_default();
        let total = items.len();
        let pag_json = if !no_pagination {
            let total_pages = total.div_ceil(per_page);
            items.truncate(per_page);
            if total_pages > 1 {
                json!({
                    "current_page": 1,
                    "total_pages": total_pages,
                    "per_page": per_page,
                })
            } else {
                Value::Null
            }
        } else {
            Value::Null
        };
        rendered_tags.extend(items.iter().cloned());
        sliced_by_mod.insert(*mid, (items, total, pag_json));
    }

    let (fc_holder, data, menu_tools, viewable_mod_ids) = build_fragment_env_from_call(
        &call,
        &mut perm,
        &course,
        me,
        is_student,
        can_view,
        can_add,
        can_edit,
        can_delete,
        can_direct_share,
        can_view_grades,
        can_manage_grades,
        rqd_extra_admin,
        &vis_mods,
        &rendered_tags,
        false,
        vis_mods.len(),
    )
    .await?;
    let fc = fc_holder.as_ctx(&course, &menu_tools, &data, &viewable_mod_ids);

    let mut result = Map::new();
    for (raw_id, mid) in &parsed_ids {
        let Some(&cm) = vis_by_id.get(mid) else {
            continue;
        };
        let (items, total, pag_json) = &sliced_by_mod[mid];
        let html = render_items_html(&fc, cm, items, *total)?;
        result.insert(
            raw_id.clone(),
            json!({
                "html": html,
                "pagination": pag_json,
            }),
        );
    }

    Ok(web_json(&call, Value::Object(result)))
}

// ============================================================================
// GET /courses/:course_id/modules/:module_id/module_html (3 reqs)
// ============================================================================

async fn module_html_action(
    call: Call,
    raw_course: String,
    raw_module: String,
    lang: Option<String>,
) -> Outcome {
    require_web_user(&call)?;
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    check_english(&call, lang.as_deref(), Some(&course)).await?;
    let module_id = parse_id(&raw_module)?;

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = ModPerm::load(&call, scope, None, &[module_id], &[]).await?;
    if !perm
        .account_feature_enabled(course.account_id, "modules_perf")
        .await?
    {
        return Err(super::not_found_message(course.id));
    }

    let (can_read, is_student, can_view, can_add, can_edit, can_delete, can_direct_share, can_view_grades, can_manage_grades, can_read_as_admin, rqd_extra_admin) =
        eval_fragment_rights(&mut perm, course.id, me).await?;
    if !can_read {
        return web_unauthorized_in(&call, false, course.id);
    }

    let vis_mods = modules_visible_to(pool, &mut perm, &course, me).await?;
    let Some(cm) = vis_mods.iter().find(|m| m.id == module_id) else {
        return Err(super::not_found_message(course.id));
    };

    // module_html never sets @viewable_module_ids, so Rails' prerequisites
    // partial raises (500) for a student when the module has prerequisites.
    if is_student && cm.prerequisites.as_deref().is_some_and(|p| p.contains("id")) {
        return Err(Fallback::nil_method("include?"));
    }

    let mod_show_setting =
        resolve_module_show_setting(pool, &mut perm, &course, me, can_read_as_admin).await?;
    if let Some(only_id) = mod_show_setting {
        if cm.id != only_id {
            return Ok(html_fragment_response(String::new(), None));
        }
    }

    let module_perf_threshold: i64 = canvas_db::settings::get(pool, "module_perf_threshold")
        .await?
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(100);
    let vis_mod_ids: HashSet<i64> = vis_mods.iter().map(|m| m.id).collect();
    let all_vis_tags =
        visible_tags_for_course(pool, &mut perm, &course, me, &vis_mod_ids).await?;
    let modules_perf_active = (all_vis_tags.len() as i64) > module_perf_threshold;

    let (mut by_mod, _) =
        load_visible_tags_by_module(pool, &mut perm, &course, &[cm.id], me, can_read_as_admin)
            .await?;
    let items = by_mod.remove(&cm.id).unwrap_or_default();

    let (fc_holder, data, menu_tools, viewable_mod_ids) = build_fragment_env_from_call(
        &call,
        &mut perm,
        &course,
        me,
        is_student,
        can_view,
        can_add,
        can_edit,
        can_delete,
        can_direct_share,
        can_view_grades,
        can_manage_grades,
        rqd_extra_admin,
        &vis_mods,
        &items,
        modules_perf_active,
        1,
    )
    .await?;
    // module_html doesn't set @module_ids_with_overrides: no "View Assign To".
    let mut data = data;
    data.module_ids_with_overrides.clear();
    let fc = fc_holder.as_ctx(&course, &menu_tools, &data, &viewable_mod_ids);
    let mut html = String::new();
    render_context_module_next(&mut html, &fc, Some(cm), &items)?;
    Ok(html_fragment_response(html, None))
}

// ============================================================================
// GET /courses/:course_id/modules (`context_modules#index` HTML — 959 reqs)
// ============================================================================

async fn index_page(
    req: Req,
    raw_course: String,
    cookie_header: Option<String>,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_course)?;
    let cid = crate::api::find::course_id_in(&req.ctx, &raw_course)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let shell = if req.ctx.login.is_some() {
        Shell::load_k5(&req).await?
    } else if login_redirect::anon_can_read_course(&req, cid).await? {
        Shell::load_anonymous(&req).await?
    } else {
        // `authorized_action(@context, nil, :read)`
        return login_redirect::unauthorized_to_login(&req, cookie_header.as_deref()).map(login_redirect::no_cache);
    };
    let pool = req.ctx.app.db.default_pool();
    let Some(course_row) = mdb::find_course(pool, cid).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let root_account_id = course_row.root_account_id;
    let (page, effects) = match index_build(&req, &shell, cid, course_row, cookie_header.as_deref(), false, false).await? {
        IndexOutcome::Unauthorized => {
            // `authorized_action(@context, @current_user, :read)`
            let opts = LoadOpts {
                k5: true,
                horizon: true,
                any_root: true,
                ..LoadOpts::default()
            };
            let ctx = CourseShell::load_opts(&req, &shell, cid, INDEX_RIGHTS, opts).await?;
            let env = pedb::course_env(pool, cid).await?.ok_or(Fallback::NOT_FOUND)?;
            let public = env.is_public.unwrap_or(false).then(|| env.name.clone().unwrap_or_default());
            return crate::routes::groups_collab::pages::render_unauthorized_page(
                &req,
                &shell,
                &headers,
                // nothing calls `js_env` before `authorized_action`
                Box::new(|p| Page {
                    js_env_from_view: true,
                    ..ctx.page_k5_mode(&shell, p)
                }),
                public.as_deref(),
                Some("modules"),
                false,
            )
            .await;
        }
        IndexOutcome::TabDisabled => {
            let response =
                crate::routes::discussions::pages::redirect_course_tab_disabled(&req, &headers, &shell.base_url, cid)?;
            // The controller records access before checking the tab.
            log_modules_access(pool, cid, shell.user.id, root_account_id, req.ctx.clock.now_naive()).await?;
            return Ok(response);
        }
        IndexOutcome::Page(page, effects) => (page, effects),
    };
    let resp = page::render(&req, &shell, page).await?;
    if let Some(effects) = effects {
        effects.run(pool).await?;
    }
    Ok(resp)
}

// ============================================================================
// Shared helpers for fragment endpoints and index
// ============================================================================

async fn eval_fragment_rights(
    perm: &mut ModPerm<'_>,
    course_id: i64,
    me: Option<i64>,
) -> Result<(bool, bool, bool, bool, bool, bool, bool, bool, bool, bool, bool), Fallback> {
    let cid = CourseId(course_id);
    let uid = me.map(UserId);
    perm.ask(|p| {
        let c = &p.facts.courses[&cid];
        let can_read = p.grants(c, uid, "read");
        let is_student = p.grants(c, uid, "participate_as_student");
        let can_add = p.grants(c, uid, "manage_course_content_add");
        let can_edit = p.grants(c, uid, "manage_course_content_edit");
        let can_delete = p.grants(c, uid, "manage_course_content_delete");
        let can_view = can_add || can_edit || can_delete;
        let can_direct_share = p.grants(c, uid, "direct_share");
        let can_view_grades = p.grants(c, uid, "view_all_grades");
        let can_manage_grades = p.grants(c, uid, "manage_grades");
        let can_read_as_admin = p.grants(c, uid, "read_as_admin");
        let rqd_extra_admin = can_read_as_admin
            || can_manage_grades
            || can_view
            || p.grants(c, uid, "manage_assignments_add")
            || p.grants(c, uid, "manage_assignments_edit")
            || p.grants(c, uid, "manage_assignments_delete");
        (
            can_read,
            is_student,
            can_view,
            can_add,
            can_edit,
            can_delete,
            can_direct_share,
            can_view_grades,
            can_manage_grades,
            can_read_as_admin,
            rqd_extra_admin,
        )
    })
    .await
}

struct FragmentCtxHolder {
    abs_ctx_url: String,
    now: chrono::NaiveDateTime,
    user_tz: crate::routes::calendar::tz::CalTz,
    course_tz: crate::routes::calendar::tz::CalTz,
    me: Option<i64>,
    is_student: bool,
    can_view: bool,
    can_add: bool,
    can_edit: bool,
    can_delete: bool,
    can_direct_share: bool,
    can_manage_speed_grader: bool,
    horizon_course: bool,
    discussion_checkpoints_enabled: bool,
    peer_review_alloc_enabled: bool,
    assignments_2_student_enabled: bool,
    additional_speedgrader_links: bool,
    commons_new_quizzes: bool,
    create_external_apps_side_tray_overrides: bool,
    rqd_check_extra: bool,
    modules_perf_active: bool,
    total_modules_count: usize,
}

impl FragmentCtxHolder {
    fn as_ctx<'a>(
        &'a self,
        course: &'a mdb::CourseRow,
        menu_tools: &'a HashMap<String, Vec<Value>>,
        data: &'a super::html_fragments::FragmentData,
        viewable_module_ids: &'a HashSet<i64>,
    ) -> FragmentCtx<'a> {
        FragmentCtx {
            locale: crate::api::locale::current(),
            course,
            abs_ctx_url: &self.abs_ctx_url,
            now: self.now,
            user_tz: &self.user_tz,
            course_tz: &self.course_tz,
            me: self.me,
            is_student: self.is_student,
            can_view: self.can_view,
            can_add: self.can_add,
            can_edit: self.can_edit,
            can_delete: self.can_delete,
            can_direct_share: self.can_direct_share,
            can_manage_speed_grader: self.can_manage_speed_grader,
            horizon_course: self.horizon_course,
            discussion_checkpoints_enabled: self.discussion_checkpoints_enabled,
            peer_review_alloc_enabled: self.peer_review_alloc_enabled,
            assignments_2_student_enabled: self.assignments_2_student_enabled,
            additional_speedgrader_links: self.additional_speedgrader_links,
            commons_new_quizzes: self.commons_new_quizzes,
            create_external_apps_side_tray_overrides: self.create_external_apps_side_tray_overrides,
            rqd_check_extra: self.rqd_check_extra,
            modules_perf_active: self.modules_perf_active,
            total_modules_count: self.total_modules_count,
            viewable_module_ids,
            menu_tools,
            data,
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn build_fragment_env_from_call(
    call: &Call,
    perm: &mut ModPerm<'_>,
    course: &mdb::CourseRow,
    me: Option<i64>,
    is_student: bool,
    can_view: bool,
    can_add: bool,
    can_edit: bool,
    can_delete: bool,
    can_direct_share: bool,
    can_view_grades: bool,
    can_manage_grades: bool,
    rqd_extra_admin: bool,
    vis_mods: &[mdb::ContextModuleRow],
    rendered_tags: &[mdb::ContentTagRow],
    modules_perf_active: bool,
    total_modules_count: usize,
) -> Result<
    (
        FragmentCtxHolder,
        super::html_fragments::FragmentData,
        HashMap<String, Vec<Value>>,
        HashSet<i64>,
    ),
    Fallback,
> {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let site_admin = crate::site_admin::id(&call.ctx).await?;
    let account_chain = pedb::account_chain_settings(pool, course.account_id).await?;
    let account_ids: Vec<i64> = account_chain.iter().map(|a| a.id).collect();

    let discussion_checkpoints_enabled = perm
        .account_feature_enabled(course.account_id, "discussion_checkpoints")
        .await?;
    let peer_review_alloc_enabled = perm
        .course_feature_enabled(course.id, "peer_review_allocation_and_grading")
        .await?;
    let assignments_2_student_enabled = perm
        .course_feature_enabled(course.id, "assignments_2_student")
        .await?;
    let additional_speedgrader_links = perm
        .account_feature_enabled(site_admin, "additional_speedgrader_links")
        .await?;
    let commons_new_quizzes = perm
        .account_feature_enabled(site_admin, "commons_new_quizzes")
        .await?;
    let create_external_apps_side_tray_overrides = perm
        .account_feature_enabled(site_admin, "create_external_apps_side_tray_overrides")
        .await?;
    let horizon_course = super::is_horizon_course(perm, course).await?;

    let large_roster_default =
        account_inherited_bool(&account_chain, "large_course_rosters", false);
    let large_roster = course_inherited_bool(
        course.settings.as_deref(),
        &account_chain,
        "large_roster",
        large_roster_default,
    );
    let can_manage_speed_grader = !large_roster && (can_manage_grades || can_view_grades);

    let rqd = account_inherited_bool(&account_chain, "restrict_quantitative_data", false)
        || course_inherited_bool(
            course.settings.as_deref(),
            &account_chain,
            "restrict_quantitative_data",
            false,
        );
    let rqd_check_extra = rqd && !rqd_extra_admin;

    let bp = pedb::course_blueprint_status(pool, course.id).await?;
    let is_child_course = matches!(bp, pedb::BlueprintStatus::Child);
    let hide_bp_lock = !is_student
        && is_child_course
        && perm
            .account_feature_enabled(
                course.account_id,
                "modules_page_hide_blueprint_lock_icon_for_children",
            )
            .await?;

    let menu_tools = load_menu_tools_for_course(
        &call.ctx, &call.origin, course.id, &account_ids, course.root_account_id,
    ).await?;

    let data = load_fragment_data(
        pool,
        perm,
        course,
        me,
        is_student,
        can_view,
        hide_bp_lock,
        discussion_checkpoints_enabled,
        peer_review_alloc_enabled,
        rendered_tags,
        vis_mods,
    )
    .await?;

    let user_tz = crate::time_parse::request_zone(&call.ctx).await?;
    let course_tz = crate::time_parse::course_zone(pool, course.time_zone.as_deref(), course.root_account_id).await?;
    let viewable_mod_ids: HashSet<i64> = vis_mods.iter().map(|m| m.id).collect();
    let holder = FragmentCtxHolder {
        abs_ctx_url: format!("/courses/{}", course.id),
        now,
        user_tz,
        course_tz,
        me,
        is_student,
        can_view,
        can_add,
        can_edit,
        can_delete,
        can_direct_share,
        can_manage_speed_grader,
        horizon_course,
        discussion_checkpoints_enabled,
        peer_review_alloc_enabled,
        assignments_2_student_enabled,
        additional_speedgrader_links,
        commons_new_quizzes,
        create_external_apps_side_tray_overrides,
        rqd_check_extra,
        modules_perf_active,
        total_modules_count,
    };
    Ok((holder, data, menu_tools, viewable_mod_ids))
}

// ============================================================================
// GET /courses/:course_id/modules/items/:id for an ExternalUrl tag (`url_show`)
// ============================================================================

const URL_SHOW_RIGHTS: &[&str] = &["read", "read_as_admin", "participate_as_student"];

/// `ApplicationHelper#iframe`: extracts `v` from `http(s)://www.youtube.com/watch?v=...`.
fn youtube_watch_video_id(url: &str) -> Option<String> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let (host, after_host) = rest.split_once('/')?;
    if host != "www.youtube.com" {
        return None;
    }
    let (path, query) = after_host.split_once('?')?;
    if path != "watch" {
        return None;
    }
    let query = query.split('#').next().unwrap_or(query);
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == "v" && !v.is_empty() {
                return Some(v.to_string());
            }
        }
    }
    None
}

/// `ContextModulesController#item_redirect` -> `content_tag_redirect` for `ExternalUrl`:
/// renders `context_modules/url_show`.
pub(super) async fn external_url_page(
    mut req: Req,
    raw_course: String,
    raw_id: String,
) -> Result<Response, Fallback> {
    let cid = crate::api::find::course_id_in(&req.ctx, &raw_course).await?.ok_or(Fallback::NOT_FOUND)?;
    let tag_id = parse_id(&raw_id)?;
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let pool = req.ctx.app.db.default_pool();
    let ctx = CourseShell::load(&req, &shell, cid, URL_SHOW_RIGHTS).await?;
    if !ctx.can("read") {
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new("Course", cid, Some("modules"))));
    }
    let me = shell.user.id;
    let Some(tag) = mdb::content_tags_by_ids(pool, &[tag_id]).await?.into_iter().find(|t| {
        t.context_id == cid
            && t.context_type == "Course"
            && t.tag_type.as_deref() == Some("context_module")
            && !t.deleted()
            && t.content_type_str() == "ExternalUrl"
    }) else {
        return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt::new("Course", cid, Some("modules"))));
    };
    let cm_id = tag.context_module_id.ok_or_else(|| Fallback::nil_method("unpublished?"))?;
    let Some(cm) = mdb::context_modules_by_ids(pool, &[cm_id]).await?.into_iter().next() else {
        return Err(Fallback::nil_method("unpublished?"));
    };
    let Some(course) = mdb::find_course(pool, cid).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(cid)],
        ..Default::default()
    };
    let mut perm = super::ModPerm::load_ctx(&req.ctx, scope, None, &[cm.id], &[tag.id]).await?;
    let (can_view_unpub, module_admin) = perm
        .ask(|p| {
            (
                p.grants(p.context_module(cm.id), Some(UserId(me)), "view_unpublished_items"),
                p.grants(p.context_module(cm.id), Some(UserId(me)), "read_as_admin"),
            )
        })
        .await?;
    if (tag.unpublished() || cm.unpublished()) && !can_view_unpub {
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new("Course", cid, Some("modules"))));
    }
    let follow_redirect = req.params.get("follow_redirect").is_some()
        && tag.new_tab == Some(true)
        && flag_enabled_on(
            &req,
            &shell,
            ContextRef::Account(shell.site_admin),
            "module_external_url_seamless_redirect",
        )
        .await?;
    let url = tag.url.clone().unwrap_or_default();

    // `@progression = evaluate_for(user)`; `uncollapse!`.
    let now = req.ctx.clock.now_naive();
    if let Some(p) = super::progression::evaluate_for(pool, &mut perm, &course, &cm, me, now).await? {
        if p.collapsed == Some(true) {
            // write-safety: uncollapse; Rails' rerun finds it uncollapsed
            mdb::update_progression_collapsed(pool, p.id, false, now).await?;
        }
    }

    // `tag.locked_for?(@current_user)` -> `ContextModule#low_level_locked_for?`.
    let locked = if module_admin {
        false
    } else if !cm.active() || cm.unlock_at.is_some_and(|u| u > now.into()) {
        true
    } else {
        let item = super::progression::ItemTag {
            tag_id: tag.id,
            context_module_id: cm.id,
            position: tag.position,
        };
        super::progression::gated_tag_locks(&req.ctx, cid, me, std::slice::from_ref(&item))
            .await?
            .get(&tag.id)
            .copied()
            .unwrap_or(false)
    };
    // `log_asset_access` runs before the lock check.
    let title = tag.title.clone().unwrap_or_default();
    let _ = canvas_db::courses_rows::log_course_asset_access(
        pool,
        me,
        cid,
        course.root_account_id,
        &format!("content_tag_{}", tag.id),
        "external_urls",
        "external_urls",
        None,
        Some(&title),
        now,
    )
    .await;
    let footer = format!(
        "<div id=\"sequence_footer\" data-course-id=\"{cid}\" data-asset-id=\"{}\" data-asset-type=\"ModuleItem\"></div>\n",
        tag.id
    );
    if locked {
        return lock_explanation_page(&req, &shell, ctx, cid, &cm, tag.id, &title, &footer, now).await;
    }
    super::progression::read_action(
        &req.ctx,
        cid,
        me,
        &[super::progression::ItemTag { tag_id: tag.id, context_module_id: cm.id, position: tag.position }],
    )
    .await?;
    if follow_redirect {
        return super::redirect_302(&url, false);
    }

    let l = shell.locale.as_str();
    let h = crate::redirect::html_escape;
    let (t, u) = (h(&title), h(&url));
    let new_tab = tag.new_tab == Some(true);
    let mut content = format!("<h1 class=\"screenreader-only\">{t}</h1>\n");
    if new_tab {
        let open = h(&crate::i18n::t_inferred(l, "Open %{title} in a new window", &[("title", &title)]));
        let opened_msg = h(&crate::i18n::t(
            l,
            "context_modules.url_show.new_tab",
            "This site was opened in a new browser window.",
            &[],
        ));
        let fallback_msg = h(&crate::i18n::t(
            l,
            "context_modules.url_show.new_tab_fallback",
            "If it didn't open automatically, select the button below.",
            &[],
        ));
        content.push_str(&format!(
            "{opened_msg}\n<div>\n{fallback_msg}\n</div>\n<div style=\"margin-top: 1em;\">\n<a id=\"open_url_button\" target=\"_blank\" class=\"btn external\" href=\"{u}\" title=\"{open}\" aria-label=\"{open}\" rel=\"noopener noreferrer\">\n{open}\n</a>\n</div>\n"
        ));
    } else {
        if url.starts_with("http://") {
            let insec = h(&crate::i18n::t_inferred(
                l,
                "You are trying to launch insecure content from within a secure site (canvas).\n            Some web browsers may prevent this content from loading.",
                &[],
            ));
            content.push_str(&format!(
                "<div class=\"alert alert-error\" id=\"insecure_content_msg\">\n<p>\n{insec}\n</p>\n</div>\n"
            ));
        }
        let left = crate::i18n::direction(l, "left");
        let iframe_tag = if let Some(vid) = youtube_watch_video_id(&url) {
            let embed = h(&format!("//www.youtube.com/embed/{vid}"));
            format!(
                "<iframe src=\"{embed}\" id=\"file_content\" title=\"Youtube video player\" style=\"width:100%; height: 400px; float:{left};\" width=\"640\" height=\"480\" frameborder=\"0\" allowfullscreen=\"allowfullscreen\"></iframe>"
            )
        } else {
            format!(
                "<iframe src=\"{u}\" id=\"file_content\" title=\"{t}\" style=\"width:100%; height: 400px; float:{left};\"></iframe>"
            )
        };
        content.push_str(&format!(
            "<ul style=\"margin-top:0\" class=\"ui-listview ui-listview-no-rounded-bottom\">\n<li class=\"active\">\n<span style=\"font-size:18px; text-align: center; padding: .2em\" class=\"ui-listview-text\">\n<a href=\"{u}\">{t}</a>\n</span>\n</li>\n<li>\n<span style=\"padding:0\" class=\"ui-listview-text\">\n{iframe_tag}\n<div class=\"clear\"></div>\n</span>\n</li>\n</ul>\n"
        ));
    }
    content.push_str(&footer);
    if new_tab {
        content.push_str("<script>\n  document.getElementById('open_url_button').click();\n</script>\n");
    }

    let page = ctx.page(Page {
        title: Some(title.clone()),
        js_bundles: vec!["file", "module_sequence_footer"],
        css_bundles: if new_tab { vec![] } else { vec!["ui_listview"] },
        // `content_tag_redirect` adds the Modules crumb; `url_show` adds the module's.
        crumbs: vec![
            Crumb::link(
                crate::i18n::t(l, "crumbs.modules", "Modules", &[]),
                format!("/courses/{cid}/modules"),
            ),
            Crumb::link(cm.name.clone().unwrap_or_default(), format!("/courses/{cid}/modules/{}", cm.id)),
            Crumb::text(title),
        ],
        active_tab: Some("modules".into()),
        js_env_from_view: true,
        content,
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

/// `context_modules/lock_explanation` for a module item `tag_id` whose
/// module locks it.
#[allow(clippy::too_many_arguments)]
pub(super) async fn lock_explanation_page(
    req: &Req,
    shell: &Shell,
    ctx: CourseShell,
    cid: i64,
    cm: &mdb::ContextModuleRow,
    tag_id: i64,
    title: &str,
    footer: &str,
    now: chrono::NaiveDateTime,
) -> Result<Response, Fallback> {
    use crate::i18n::{datetime_string_event, t, t_wrapped};
    let locale = shell.locale.as_str();
    let module = cm.name.as_deref().unwrap_or_default();
    let mut expl = if cm.unpublished() {
        t_wrapped(
            locale,
            "messages.content_unpublished_module",
            "This content is part of an unpublished module and is not available yet.",
            &[],
            &[],
        )
    } else if let Some(unlock) = cm.unlock_at.filter(|time| *time > now.into()) {
        let zone = crate::time_parse::request_zone(&req.ctx).await?;
        let local = zone.utc_to_local(unlock.representative);
        let time = datetime_string_event(locale, unlock.with_clock(local), zone.utc_to_local(now));
        t_wrapped(
            locale,
            "messages.content_module_time_locked",
            "This content is part of the module *%{module}*, which is locked until %{time}.",
            &[("module", module), ("time", &time)],
            &["<b>\\1</b>"],
        )
    } else {
        t_wrapped(
            locale,
            "messages.content_locked_module",
            "This content is part of the module *%{module}* and hasn't been unlocked yet.",
            &[("module", module)],
            &["<b>\\1</b>"],
        )
    };
    let mut js = vec!["module_sequence_footer"];
    if !cm.unpublished() {
        js.push("prerequisites_lookup");
        canvas_serializers::locked_for::append_prerequisites(
            &mut expl, &shell.base_url, cid, cm.id, &format!("content_tag_{tag_id}"),
            |wrapper| t_wrapped(locale, "messages.visit_modules_page",
                "*Visit the course modules page for information on how to unlock this content.*", &[], &[wrapper]),
        );
    }
    let page = ctx.page(Page {
        title: Some(title.to_string()),
        js_bundles: js,
        crumbs: vec![
            Crumb::link(
                t(locale, "crumbs.modules", "Modules", &[]),
                format!("/courses/{cid}/modules"),
            ),
            Crumb::link(cm.name.clone().unwrap_or_default(), format!("/courses/{cid}/modules")),
            Crumb::text(title.to_string()),
        ],
        active_tab: Some("modules".into()),
        content: format!("<h2>{}</h2>\n{expl}\n\n{footer}", crate::redirect::html_escape(&title)),
        // `content_tag_redirect` renders it before any `js_env`
        js_env_from_view: true,
        ..Page::default()
    });
    page::render(req, shell, page).await
}
