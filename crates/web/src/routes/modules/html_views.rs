//! `ContextModulesController` HTML views:
//! - `GET /courses/:course_id/modules` (`index` — V2 React shell + Classic ERB)
//! - `GET /courses/:course_id/modules/progressions` (`progressions` HTML)
//! - `GET /courses/:course_id/modules/:module_id/items_html` (`items_html`)
//! - `GET /courses/:course_id/modules/bulk_items_html` (`bulk_items_html`)
//! - `GET /courses/:course_id/modules/:module_id/module_html` (`module_html`)

use crate::routes::auth::login_redirect;
use std::collections::{HashMap, HashSet};

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use canvas_db::accounts_ext_rows as aedb;
use canvas_db::feature_flags::ContextRef;
use canvas_db::modules_html_rows as mhdb;
use canvas_db::modules_rows as mdb;
use canvas_db::page_env_store as pedb;
use canvas_flags::{Env as FlagEnv, Target as FlagTarget};
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::time as ser_time;
use canvas_serializers::user::UserArgs;
use canvas_serializers::{Need, Rows, View};
use serde_json::{Map, Value, json};

use super::html_fragments::{
    ClassicContentArgs, FragmentCtx, MODULES_KEYBOARD_NAV_HTML, load_fragment_data,
    load_visible_tags_by_module, render_classic_content_next, render_context_module_next,
    render_items_html,
};
use super::{
    ModPerm, Outcome, accept_language, check_english,
    da_filter_user_ids, find_course, modules_visible_to, parse_id, require_web_user, ruby_array,
    web_json, web_status_json, web_unauthorized_in,
};
use crate::AppState;
use crate::api::{self, Call, Fallback, Page as ApiPage};
use crate::page::env_helpers::{
    ConditionalReleaseOpts, account_inherited_bool, course_date_range_json, course_inherited_bool,
    insert_conditional_release_js_env, insert_tutorial_js_env, section_list_json,
};
use crate::page::nav::{Crumb, TAB_MODULES};
use crate::page::rce::module_menu_hashes;
use crate::page::{self, CourseShell, LoadOpts, Owner, Page, Req, Shell};
use crate::policy_flags::PolicyFlags;

mod tool_item;
pub(super) use tool_item::external_tool_item_page;

const PROGRESSIONS_RIGHTS: &[&str] = &["read", "read_as_admin", "view_all_grades", "use_student_view"];

const INDEX_RIGHTS: &[&str] = &[
    "read",
    "read_as_admin",
    "manage",
    "manage_course_content_add",
    "manage_course_content_edit",
    "manage_course_content_delete",
    "manage_assignments_add",
    "manage_assignments_edit",
    "manage_assignments_delete",
    "manage_files_edit",
    "manage_grades",
    "view_all_grades",
    "direct_share",
    "view_unpublished_items",
    "manage_tags_add",
    "manage_tags_delete",
    "manage_tags_manage",
    "use_student_view",
    "participate_as_student",
];

const ALL_MENU_PLACEMENTS: &[&str] = &[
    "assignment_menu",
    "discussion_topic_menu",
    "file_menu",
    "module_menu",
    "quiz_menu",
    "wiki_page_menu",
    "module_index_menu",
    "module_group_menu",
    "module_index_menu_modal",
    "module_menu_modal",
];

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

async fn flag_enabled_on(
    req: &Req,
    shell: &Shell,
    ctx_ref: ContextRef,
    name: &str,
) -> Result<bool, Fallback> {
    let fenv = FlagEnv {
        pool: req.ctx.app.db.default_pool(),
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let target = FlagTarget::existing(&fenv, ctx_ref)
        .await
        .map_err(crate::routes::graphql::raised::db_err)?;
    fenv.feature_enabled(&target, name)
        .await
        .map_err(crate::routes::graphql::raised::db_err)
}

fn cookie_value<'a>(cookie_header: Option<&'a str>, name: &str) -> Option<&'a str> {
    let header = cookie_header?;
    for part in header.split(';') {
        let trimmed = part.trim();
        if let Some((k, v)) = trimmed.split_once('=') {
            if k.trim() == name {
                return Some(v.trim());
            }
        }
    }
    None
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

async fn serialize_users(
    req: &Req,
    shell: &Shell,
    course_id: i64,
    user_ids: &[i64],
    includes: &[&str],
    excludes: &[&str],
) -> Result<Vec<Value>, Fallback> {
    if user_ids.is_empty() {
        return Ok(vec![]);
    }
    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let domain_root = shell.root.id;
    let need = Need {
        course: Some(course_id),
        users: user_ids.to_vec(),
        viewer: Some(me),
        ..Default::default()
    };
    let rows = Rows::load(pool, &need, domain_root).await?;
    let mut gscope = rows.policy_scope(Some(me), domain_root);
    gscope
        .accounts
        .extend([AccountId(shell.site_admin), AccountId(domain_root)]);
    let facts = load_groups(pool, &gscope).await?;
    let mut pflags = PolicyFlags::new(&req.ctx.app.flags);
    let fenv = FlagEnv {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(domain_root),
        local: req.ctx.app.test_mode,
    };
    let now = req.ctx.clock.now_naive();
    let origin = shell.base_url.as_str();
    let inc_vec: Vec<String> = includes.iter().map(|s| (*s).to_string()).collect();
    let exc_vec: Vec<String> = excludes.iter().map(|s| (*s).to_string()).collect();
    let out: Result<Vec<Value>, canvas_serializers::Unported> = pflags
        .settle(&fenv, |features| {
            let policy = Policy::new(&facts, features, now);
            let view = View {
                p: &policy,
                rows: &rows,
                viewer: Some(me),
                domain_root,
                origin,
            };
            let mut list = Vec::with_capacity(user_ids.len());
            for &uid in user_ids {
                if !rows.users.contains_key(&uid) {
                    continue;
                }
                let args = UserArgs {
                    user: uid,
                    course: Some(course_id),
                    includes: &inc_vec,
                    excludes: &exc_vec,
                    enrollments: None,
                };
                match view.user_json(&args) {
                    Ok(m) => list.push(Value::Object(m)),
                    Err(e) => return Err(e),
                }
            }
            Ok(list)
        })
        .await?;
    Ok(out?)
}

pub(crate) async fn load_menu_tools_for_course(
    ctx: &crate::Ctx,
    base_url: &str,
    cid: i64,
    account_ids: &[i64],
    root: i64,
) -> Result<HashMap<String, Vec<Value>>, Fallback> {
    let pool = ctx.app.db.default_pool();
    let next = crate::policy_flags::enabled(ctx, ContextRef::Account(root), "lti_registrations_next").await?;
    let mut map = HashMap::new();
    for &placement in ALL_MENU_PLACEMENTS {
        let hashes = module_menu_hashes(pool, base_url, placement, cid, account_ids, next).await?;
        map.insert(placement.to_string(), hashes);
    }
    Ok(map)
}

/// `Lti::AppLaunchCollator.launch_definitions(@menu_tools[type], [type])` for the modal
/// placements of `module_tool_definitions`.
pub(crate) async fn modal_launch_definitions(
    pool: &canvas_db::PgPool,
    cid: i64,
    account_ids: &[i64],
    placement: &str,
) -> Result<Vec<Value>, Fallback> {
    let mut tools =
        pedb::active_tools_with_placement(pool, "Course", cid, account_ids, placement).await?;
    // `ContextToolFinder#all_tools_sorted_array` sorts by `sort_key` (name collation, id).
    tools.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.id.cmp(&b.id)));
    let ids: Vec<i64> = tools.iter().map(|t| t.id).collect();
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let rows: HashMap<i64, canvas_db::lti_rows::ExternalToolRow> =
        canvas_db::lti_rows::find_external_tools_by_ids(pool, &ids)
            .await?
            .into_iter()
            .map(|t| (t.id, t))
            .collect();
    let mut placements: HashMap<i64, Vec<String>> = HashMap::new();
    for (tid, p) in canvas_db::lti_rows::placements_for_tools(pool, &ids).await? {
        placements.entry(tid).or_default().push(p);
    }
    let wanted = [placement.to_string()];
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        let Some(t) = rows.get(&id) else { continue };
        let tp = placements.get(&id).map(Vec::as_slice).unwrap_or(&[]);
        out.push(crate::routes::lti::lti1_launch_definition(t, tp, &wanted, &HashMap::new(), false)?);
    }
    Ok(out)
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

enum IndexOutcome<'a> {
    Page(Page, Option<IndexEffects<'a>>),
    Unauthorized,
    TabDisabled,
}

/// The classic modules content `courses#show` renders when the course
/// home view is modules (`_content_next` with `course_home: true`).
pub(crate) struct CourseHomeModules {
    pub env: Map<String, Value>,
    pub raw_env_paths: Vec<String>,
    pub content: String,
    pub keyboard_navigation: Option<String>,
    pub instui_header: bool,
    pub can_add_or_edit: bool,
}

/// `load_modules` plus `_content_next` for the course home page. The
/// caller has already authorized `read`; no side effects run here.
pub(crate) async fn course_home_classic(
    req: &Req,
    shell: &Shell,
    cid: i64,
) -> Result<CourseHomeModules, Fallback> {
    course_home_classic_inner(req, shell, cid, false).await
}

/// Like [`course_home_classic`] for K-5 subject courses (`k5_dashboard`):
/// loads `CourseShell::load_k5` and always renders classic `_content_next`.
pub(crate) async fn course_home_classic_k5(
    req: &Req,
    shell: &Shell,
    cid: i64,
) -> Result<CourseHomeModules, Fallback> {
    course_home_classic_inner(req, shell, cid, true).await
}

async fn course_home_classic_inner(
    req: &Req,
    shell: &Shell,
    cid: i64,
    k5_subject_home: bool,
) -> Result<CourseHomeModules, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let Some(course_row) = mdb::find_course(pool, cid).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let name = course_row.name.clone().unwrap_or_default();
    let mut page = match index_build(req, shell, cid, course_row, None, true, k5_subject_home).await? {
        IndexOutcome::Page(page, _) => page,
        IndexOutcome::Unauthorized | IndexOutcome::TabDisabled => return Err(Fallback::UNAUTHORIZED),
    };
    // `_content_next` with `course_home: true` swaps the h1 for these.
    let heading = crate::redirect::html_escape(&crate::i18n::t(
        &shell.locale, "context_modules.content_next.headings.course_modules", "Course Modules", &[],
    ));
    page.content = page.content.replacen(
        &format!(r##"<h1 class="context-modules-title screenreader-only">{heading}</h1>"##),
        &format!(
            r##"<div class="screenreader-only">{}</div><h2 class="context-modules-title screenreader-only">{heading}</h2>"##,
            crate::redirect::html_escape(&name)
        ),
        1,
    );
    Ok(CourseHomeModules {
        instui_header: !page.js_bundles.contains(&"context_modules_publish_menu"),
        can_add_or_edit: page.js_bundles.contains(&"select_content_dialog"),
        env: page.env,
        raw_env_paths: page.raw_env_paths,
        content: page.content,
        keyboard_navigation: page.keyboard_navigation,
    })
}

async fn index_build<'a>(
    req: &'a Req,
    shell: &Shell,
    cid: i64,
    course_row: mdb::CourseRow,
    cookie_header: Option<&str>,
    course_home: bool,
    k5_subject_home: bool,
) -> Result<IndexOutcome<'a>, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let ctx = if k5_subject_home {
        CourseShell::load_k5(req, shell, cid, INDEX_RIGHTS).await?
    } else {
        // `get_context` finds courses under any root account
        let opts = LoadOpts {
            k5: true,
            horizon: !course_home,
            any_root: true,
            ..LoadOpts::default()
        };
        CourseShell::load_opts(req, shell, cid, INDEX_RIGHTS, opts).await?
    };
    let user_tz = shell.zone()?;
    let course_tz = crate::time_parse::course_zone(pool, course_row.time_zone.as_deref(), course_row.root_account_id).await?;
    // `csp_enabled?` reads the course's own root account
    let other_root = course_row.root_account_id != shell.root.id;
    let csp_flag = other_root
        && flag_enabled_on(&req, &shell, ContextRef::Account(course_row.root_account_id), "javascript_csp").await?;
    let csp = crate::page::csp::other_root_course_env(
        pool, shell, cid, course_row.account_id, course_row.root_account_id, csp_flag,
    )
    .await?;
    let horizon_course = ctx.horizon_course();
    if !ctx.can("read") {
        return Ok(IndexOutcome::Unauthorized);
    }
    let is_student = ctx.can("participate_as_student");
    if is_student && !course_home && !ctx.tab_enabled(TAB_MODULES) {
        return Ok(IndexOutcome::TabDisabled);
    }

    let can_read_as_admin = ctx.can("read_as_admin");
    // The home caller has already selected the classic renderer.
    let use_rewrite = if course_home {
        false
    } else if can_read_as_admin {
        flag_enabled_on(
            &req,
            &shell,
            ContextRef::Account(course_row.root_account_id),
            "modules_page_rewrite",
        )
        .await?
    } else {
        flag_enabled_on(
            &req,
            &shell,
            ContextRef::Course(cid),
            "modules_page_rewrite_student_view",
        )
        .await?
    };

    let me = shell.user.id;
    let viewer = (!shell.anonymous).then_some(me);
    let now = req.ctx.clock.now_naive();
    let base_url = shell.base_url.clone();
    let course_name = ctx.course.name.clone().unwrap_or_default();

    let course_env = pedb::course_env(pool, cid)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let account_chain = pedb::account_chain_settings(pool, course_row.account_id).await?;
    let account_ids: Vec<i64> = account_chain.iter().map(|a| a.id).collect();
    let term_id = mhdb::course_enrollment_term_id(pool, cid).await?;
    let (gp_group, gp_rows) =
        canvas_db::gradebook_rows::course_grading_periods(pool, cid, term_id.unwrap_or(0)).await?;

    let allow_web_export = account_inherited_bool(&account_chain, "enable_offline_web_export", false)
        && course_inherited_bool(
            course_row.settings.as_deref(),
            &account_chain,
            "enable_offline_web_export",
            false,
        )
        && (is_student || can_read_as_admin);
    let last_web_export = if allow_web_export {
        mhdb::last_web_zip_export_created_at(pool, cid, me).await?
    } else {
        None
    };

    let menu_tools =
        load_menu_tools_for_course(&req.ctx, &base_url, cid, &account_ids, course_row.root_account_id).await?;
    let index_menu_tools = menu_tools.get("module_index_menu").cloned().unwrap_or_default();
    let group_menu_tools = menu_tools.get("module_group_menu").cloned().unwrap_or_default();
    let module_menu_tools = menu_tools.get("module_menu").cloned().unwrap_or_default();
    let index_modal_tools = menu_tools.get("module_index_menu_modal").cloned().unwrap_or_default();
    let allow_menu_tools = ctx.can("manage_course_content_add")
        && (!index_menu_tools.is_empty() || !index_modal_tools.is_empty());
    let index_modal_defs =
        modal_launch_definitions(pool, cid, &account_ids, "module_index_menu_modal").await?;
    let module_modal_defs =
        modal_launch_definitions(pool, cid, &account_ids, "module_menu_modal").await?;

    let rqd = account_inherited_bool(&account_chain, "restrict_quantitative_data", false)
        || course_inherited_bool(
            course_row.settings.as_deref(),
            &account_chain,
            "restrict_quantitative_data",
            false,
        );
    let rqd_for_user = rqd && !can_read_as_admin;

    let mut perm = load_mod_perm_from_req(&req, &shell, cid).await?;
    let mut modules = modules_visible_to(pool, &mut perm, &course_row, viewer).await?;
    modules.truncate(1000);
    let mod_ids: Vec<i64> = modules.iter().map(|m| m.id).collect();
    let mod_id_set: HashSet<i64> = mod_ids.iter().copied().collect();

    let visible_tags =
        visible_tags_for_course(pool, &mut perm, &course_row, viewer, &mod_id_set).await?;

    let can_add = ctx.can("manage_course_content_add");
    let can_edit = ctx.can("manage_course_content_edit");
    let can_delete = ctx.can("manage_course_content_delete");
    let can_view = can_add || can_edit || can_delete;
    let can_view_grades = ctx.can("view_all_grades");

    let module_file_details = if can_view {
        build_module_file_details(pool, &visible_tags).await?
    } else {
        Value::Null
    };
    // `usage_rights` is an AR object when `js_env` stringifies ids, so its ids stay numbers
    let usage_rights_paths: Vec<String> = module_file_details
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, v)| v.pointer("/content_details/usage_rights").is_some())
        .map(|(k, _)| format!("MODULE_FILE_DETAILS.{k}.content_details.usage_rights"))
        .collect();

    let assign_to_tags =
        account_inherited_bool(&account_chain, "allow_assign_to_differentiation_tags", false);
    let can_manage_tags = (ctx.can("manage_tags_add")
        || ctx.can("manage_tags_manage")
        || ctx.can("manage_tags_delete"))
        && assign_to_tags;
    let peer_review_alloc = flag_enabled_on(
        &req,
        &shell,
        ContextRef::Course(cid),
        "peer_review_allocation_and_grading",
    )
    .await?;

    let quizzes_next_flag =
        flag_enabled_on(&req, &shell, ContextRef::Course(cid), "quizzes_next").await?;
    let new_quizzes_enabled = if quizzes_next_flag {
        mhdb::course_has_quiz_lti_tool(pool, cid, &account_ids).await?
    } else {
        false
    };
    let new_quizzes_by_default = new_quizzes_enabled
        && flag_enabled_on(
            &req,
            &shell,
            ContextRef::Course(cid),
            "new_quizzes_by_default",
        )
        .await?;

    let new_sis_integrations = flag_enabled_on(
        &req,
        &shell,
        ContextRef::Account(course_row.account_id),
        "new_sis_integrations",
    )
    .await?;
    let sis_syncing = account_inherited_bool(&account_chain, "sis_syncing", false);
    let sis_due_date_flag =
        account_inherited_bool(&account_chain, "sis_require_assignment_due_date", false);
    let due_date_required = sis_syncing && sis_due_date_flag && new_sis_integrations;
    let sis_default_grade_export =
        account_inherited_bool(&account_chain, "sis_default_grade_export", false);
    let default_post_to_sis = sis_default_grade_export && !due_date_required;
    let post_to_sis = crate::page::sis_grade_export_enabled(&req, &shell, Some(cid), course_row.account_id).await?;
    let publish_final_grade = aedb::find_plugin_setting(pool, "grade_export")
        .await
        .map_err(crate::api::raised::db_err)?
        .is_some_and(|r| !r.disabled.unwrap_or(false));
    let discussion_checkpoints = flag_enabled_on(
        &req,
        &shell,
        ContextRef::Account(course_row.account_id),
        "discussion_checkpoints",
    )
    .await?;
    let usage_rights_required = course_inherited_bool(
        course_row.settings.as_deref(),
        &account_chain,
        "usage_rights_required",
        false,
    );

    let bp = pedb::course_blueprint_status(pool, cid).await?;
    let is_master_course = matches!(bp, pedb::BlueprintStatus::Master);
    let is_child_course = matches!(bp, pedb::BlueprintStatus::Child);
    let hide_blueprint_lock_for_children = !is_student
        && is_child_course
        && flag_enabled_on(
            &req,
            &shell,
            ContextRef::Account(course_row.account_id),
            "modules_page_hide_blueprint_lock_icon_for_children",
        )
        .await?;
    let feature_student_mod_sel = flag_enabled_on(
        &req,
        &shell,
        ContextRef::Account(course_row.account_id),
        "modules_student_module_selection",
    )
    .await?;
    let feature_teacher_mod_sel = flag_enabled_on(
        &req,
        &shell,
        ContextRef::Account(course_row.account_id),
        "modules_teacher_module_selection",
    )
    .await?;
    let seamless_ext_url = flag_enabled_on(
        &req,
        &shell,
        ContextRef::Account(shell.site_admin),
        "module_external_url_seamless_redirect",
    )
    .await?;

    let module_perf_threshold: i64 = canvas_db::settings::get(pool, "module_perf_threshold")
        .await?
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(100);
    let module_perf_page_size: i64 = canvas_db::settings::get(pool, "module_perf_page_size")
        .await?
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(10);
    let tags_count = visible_tags.len() as i64;
    let modules_are_paginated = tags_count > module_perf_threshold;
    let page_size = if modules_are_paginated {
        module_perf_page_size
    } else {
        module_perf_threshold
    };

    let progress_id = mhdb::active_module_batch_progress_id(pool, cid).await?;
    let large_roster_default =
        account_inherited_bool(&account_chain, "large_course_rosters", false);
    let large_roster = course_inherited_bool(
        course_row.settings.as_deref(),
        &account_chain,
        "large_roster",
        large_roster_default,
    );
    let allows_speed_grader = !large_roster;
    let can_manage_speed_grader =
        allows_speed_grader && (ctx.can("manage_grades") || can_view_grades);

    let mut env = Map::new();
    env.insert("course_id".into(), json!(cid));
    env.insert(
        "CONTEXT_IS_AVAILABLE".into(),
        json!(course_row.workflow_state == "available"),
    );
    env.insert("CONTEXT_URL_ROOT".into(), json!(format!("/courses/{cid}")));
    env.insert(
        "FILES_CONTEXTS".into(),
        json!([{ "asset_string": format!("course_{cid}") }]),
    );
    env.insert("MODULE_FILE_DETAILS".into(), module_file_details);
    env.insert(
        "MODULE_FILE_PERMISSIONS".into(),
        json!({
            "usage_rights_required": usage_rights_required,
            "manage_files_edit": ctx.can("manage_files_edit"),
        }),
    );
    env.insert(
        "ALLOW_ASSIGN_TO_DIFFERENTIATION_TAGS".into(),
        json!(assign_to_tags),
    );
    env.insert(
        "CAN_MANAGE_DIFFERENTIATION_TAGS".into(),
        json!(can_manage_tags),
    );
    env.insert(
        "PEER_REVIEW_ALLOCATION_AND_GRADING_ENABLED".into(),
        json!(peer_review_alloc),
    );
    env.insert(
        "MODULE_TOOLS".into(),
        json!({
            "module_index_menu": index_menu_tools,
            "module_group_menu": group_menu_tools,
            "module_menu": module_menu_tools,
            "module_index_menu_modal": index_modal_defs,
            "module_menu_modal": module_modal_defs,
        }),
    );
    env.insert("DEFAULT_POST_TO_SIS".into(), json!(default_post_to_sis));
    env.insert("PUBLISH_FINAL_GRADE".into(), json!(publish_final_grade));
    env.insert("restrict_quantitative_data".into(), json!(rqd_for_user));
    env.insert("NEW_QUIZZES_ENABLED".into(), json!(new_quizzes_enabled));
    env.insert(
        "NEW_QUIZZES_BY_DEFAULT".into(),
        json!(new_quizzes_by_default),
    );
    if is_master_course || is_child_course {
        env.insert(
            "MASTER_COURSE_SETTINGS".into(),
            json!({
                "IS_MASTER_COURSE": is_master_course,
                "IS_CHILD_COURSE": is_child_course,
                "MASTER_COURSE_DATA_URL": format!(
                    "/courses/{cid}/modules/items/master_course_info"
                ),
            }),
        );
    }
    if hide_blueprint_lock_for_children {
        env.insert("HIDE_BLUEPRINT_LOCK_ICON_FOR_CHILDREN".into(), json!(true));
    }
    let mut mod_features = Map::new();
    if can_edit && (feature_student_mod_sel || feature_teacher_mod_sel) {
        if feature_student_mod_sel {
            mod_features.insert("STUDENT_MODULE_SELECTION".into(), json!(true));
        }
        if feature_teacher_mod_sel {
            mod_features.insert("TEACHER_MODULE_SELECTION".into(), json!(true));
        }
    }
    if seamless_ext_url {
        mod_features.insert("SEAMLESS_EXTERNAL_URL_REDIRECT".into(), json!(true));
    }
    if use_rewrite {
        mod_features.insert("PAGE_SIZE".into(), json!(page_size));
        mod_features.insert("MODULES_ARE_PAGINATED".into(), json!(modules_are_paginated));
    }
    env.insert("MODULE_FEATURES".into(), Value::Object(mod_features));

    let cs = Settings::parse(course_row.settings.as_deref());
    let default_due_time = cs
        .word("default_due_time")
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            account_chain.iter().find_map(|a| {
                Settings::parse(a.settings.as_deref())
                    .word("default_due_time")
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            })
        });
    if let Some(ddt) = default_due_time {
        env.insert("DEFAULT_DUE_TIME".into(), json!(ddt));
    }

    let sections = pedb::active_course_sections(pool, cid).await?;
    env.insert("HAS_GRADING_PERIODS".into(), json!(!gp_rows.is_empty()));
    env.insert("VALID_DATE_RANGE".into(), course_date_range_json(&course_env));
    env.insert("POST_TO_SIS".into(), json!(post_to_sis));
    env.insert("SECTION_LIST".into(), section_list_json(&sections, false));
    env.insert(
        "DUE_DATE_REQUIRED_FOR_ACCOUNT".into(),
        json!(due_date_required),
    );
    env.insert(
        "DISCUSSION_CHECKPOINTS_ENABLED".into(),
        json!(discussion_checkpoints),
    );

    // `GradingPeriod.json_for(@context, @current_user)` (`set_js_module_data`)
    if !gp_rows.is_empty() {
        let fenv = FlagEnv {
            pool,
            registry: &req.ctx.app.flags,
            site_admin_id: Some(shell.site_admin),
            domain_root_account_id: Some(shell.root.id),
            local: req.ctx.app.test_mode,
        };
        let (periods, _) = crate::routes::gradebook::build_grading_periods_json(
            pool, &fenv, shell, &ctx, gp_group.as_ref(), &gp_rows, now,
        )
        .await?;
        env.insert("active_grading_periods".into(), Value::Array(periods));
    }
    let can_read_or_manage_assignments = ctx.can("read")
        || ctx.can("manage_assignments_add")
        || ctx.can("manage_assignments_edit")
        || ctx.can("manage_assignments_delete");
    insert_conditional_release_js_env(
        &mut env,
        pool,
        &course_env,
        &account_chain,
        true,
        &ConditionalReleaseOpts {
            active_rules_at: Some(req.ctx.clock.now_naive()),
            can_read_or_manage_assignments,
        },
    )
    .await?;

    let fenv = FlagEnv {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    insert_tutorial_js_env(&mut env, pool, &fenv, &shell, true, ctx.can("manage")).await?;

    env.insert(
        "CONTEXT_MODULE_ASSIGNMENT_INFO_URL".into(),
        json!(format!("/courses/{cid}/modules/items/assignment_info")),
    );
    env.insert(
        "CONTEXT_MODULE_ESTIMATED_DURATION_INFO_URL".into(),
        json!(format!(
            "/courses/{cid}/modules/items/estimated_duration_info"
        )),
    );

    let menu_tools_raw: Vec<Value> = index_menu_tools
        .iter()
        .map(|t| (t, "module_index_menu"))
        .chain(index_modal_tools.iter().map(|t| (t, "module_index_menu_modal")))
        .map(|(t, launch_type)| {
            json!({
                "href": t.get("base_url").cloned().unwrap_or(Value::Null),
                "data-tool-id": t.get("id").cloned().unwrap_or(Value::Null),
                "data-tool-launch-type": launch_type,
                "data-tool-launch-method": t.get("launch_method").cloned().unwrap_or_else(|| json!("")),
                "class": "menu_tray_tool_link",
                "title": t.get("title").cloned().unwrap_or(Value::Null),
            })
        })
        .collect();

    let (title, js_bundles, css_bundles, content, keyboard_navigation) = if use_rewrite {
        let (is_observer, obs_students) = mhdb::observer_module_students(pool, cid, me).await?;
        let cookie_name = format!("k5_observed_user_for_{me}");
        let selected_cookie = cookie_value(cookie_header.as_deref(), &cookie_name);
        let observed_student_val = if is_observer && !obs_students.is_empty() {
            let chosen = selected_cookie
                .and_then(|sel| obs_students.iter().find(|(id, _)| id.to_string() == sel))
                .unwrap_or(&obs_students[0]);
            json!({ "id": chosen.0.to_string(), "name": chosen.1 })
        } else {
            Value::Null
        };

        let observed_user_ids = mhdb::observed_user_ids_for_course(pool, me, cid).await?;
        let observed_users_list = serialize_users(
            &req,
            &shell,
            cid,
            &observed_user_ids,
            &["avatar_url"],
            &["pseudonym"],
        )
        .await?;

        let last_export_date = last_web_export
            .map(|dt| Value::String(datetime_string_in(dt, now, &user_tz)))
            .unwrap_or(Value::Null);
        env.insert(
            "CONTEXT_MODULES_HEADER_PROPS".into(),
            json!({
                "title": "Modules",
                "viewProgress": {
                    "label": "View Progress",
                    "url": format!("/courses/{cid}/modules/progressions"),
                    "visible": can_view_grades,
                },
                "publishMenu": {
                    "courseId": cid,
                    "runningProgressId": progress_id,
                    "disabled": modules.is_empty(),
                    "visible": can_edit,
                },
                "addModule": {
                    "label": "Add Module",
                    "visible": can_add,
                },
                "moreMenu": {
                    "label": "Modules Settings",
                    "menuTools": {
                        "items": menu_tools_raw,
                        "visible": allow_menu_tools,
                    },
                    "exportCourseContent": {
                        "label": "Export Course Content",
                        "url": format!("/courses/{cid}/start_offline_web_export"),
                        "visible": if allow_web_export { Value::Bool(true) } else { Value::Null },
                    },
                },
                "lastExport": {
                    "label": "Last Export: ",
                    "url": format!("/courses/{cid}/offline_web_exports"),
                    "date": last_export_date,
                    "visible": last_web_export.is_some(),
                },
            }),
        );
        if !observed_users_list.is_empty() {
            env.insert(
                "OBSERVER_OPTIONS".into(),
                json!({
                    "OBSERVED_USERS_LIST": observed_users_list,
                    "CAN_ADD_OBSERVEE": false,
                }),
            );
        }
        env.insert(
            "MODULES_PERMISSIONS".into(),
            json!({
                "canAdd": can_add,
                "canEdit": can_edit,
                "canDelete": can_delete,
                "canView": can_view,
                "canViewUnpublished": can_read_as_admin,
                "canDirectShare": ctx.can("direct_share"),
                "readAsAdmin": can_read_as_admin,
                "canManageSpeedGrader": can_manage_speed_grader,
            }),
        );
        env.insert(
            "MODULES_OBSERVER_INFO".into(),
            json!({
                "isObserver": is_observer,
                "observedStudent": observed_student_val,
                "courseName": course_name,
            }),
        );
        env.insert(
            "PAGE_TITLE".into(),
            json!(format!("Course Modules: {course_name}")),
        );

        (
            None,
            vec!["context_modules_v2"],
            vec!["content_next", "context_modules2", "context_modules_v2"],
            String::new(),
            None,
        )
    } else {
        // Classic ERB view (`index.html.erb` -> `_content_next.html.erb`)
        let modules_perf_flag = flag_enabled_on(
            &req,
            &shell,
            ContextRef::Account(course_row.account_id),
            "modules_perf",
        )
        .await?;
        let modules_perf_active = modules_perf_flag && (tags_count > module_perf_threshold);

        let progs = mdb::progressions_for_user(pool, me, &mod_ids).await?;
        let collapsed_modules: Vec<i64> = progs
            .iter()
            .filter(|p| p.collapsed == Some(true))
            .filter_map(|p| p.context_module_id)
            .collect();
        let expanded_modules: Vec<i64> = progs
            .iter()
            .filter(|p| p.collapsed == Some(false))
            .filter_map(|p| p.context_module_id)
            .collect();

        env.insert("COLLAPSED_MODULES".into(), json!(collapsed_modules));
        env.insert("IS_STUDENT".into(), json!(is_student));
        env.insert("COURSE_ID".into(), json!(cid));
        env.insert("PUBLISH_MENU_PROGRESS_ID".into(), json!(progress_id));
        env.insert("NO_MODULE_PROGRESSIONS".into(), json!(large_roster));
        env.insert("FEATURE_MODULES_PERF".into(), json!(modules_perf_active));
        env.insert("EXPANDED_MODULES".into(), json!(expanded_modules));

        let instui_header = shell.flag(Owner::SiteAdmin, "instui_header");
        let additional_speedgrader_links = flag_enabled_on(
            &req,
            &shell,
            ContextRef::Account(shell.site_admin),
            "additional_speedgrader_links",
        )
        .await?;
        let commons_new_quizzes = shell.flag(Owner::SiteAdmin, "commons_new_quizzes");
        let create_ext_tray = shell.flag(
            Owner::SiteAdmin,
            "create_external_apps_side_tray_overrides",
        );
        let assignments_2_student_enabled = flag_enabled_on(
            &req,
            &shell,
            ContextRef::Course(cid),
            "assignments_2_student",
        )
        .await?;
        let prefers_no_kb = shell.flag(Owner::User, "disable_keyboard_shortcuts");

        let mod_show_setting =
            resolve_module_show_setting(pool, &mut perm, &course_row, viewer, can_read_as_admin)
                .await?;
        let modules_to_show: Vec<mdb::ContextModuleRow> = match mod_show_setting {
            Some(only_id) => modules.iter().filter(|m| m.id == only_id).cloned().collect(),
            None => modules.clone(),
        };
        let show_mod_ids: Vec<i64> = modules_to_show.iter().map(|m| m.id).collect();
        let (items_by_mod, rendered_tags) = load_visible_tags_by_module(
            pool,
            &mut perm,
            &course_row,
            &show_mod_ids,
            viewer,
            can_read_as_admin,
        )
        .await?;

        let frag_data = load_fragment_data(
            pool,
            &mut perm,
            &course_row,
            viewer,
            is_student,
            can_view,
            hide_blueprint_lock_for_children,
            discussion_checkpoints,
            peer_review_alloc,
            &rendered_tags,
            &modules,
        )
        .await?;

        let rqd_extra_admin = can_read_as_admin
            || ctx.can("manage_grades")
            || ctx.can("manage_assignments_add")
            || ctx.can("manage_assignments_edit")
            || ctx.can("manage_assignments_delete")
            || can_view;
        let rqd_check_extra = rqd && !rqd_extra_admin;

        let abs_ctx_url = format!("/courses/{cid}");
        let fc = FragmentCtx {
            locale: &shell.locale,
            course: &course_row,
            abs_ctx_url: &abs_ctx_url,
            now,
            user_tz: &user_tz,
            course_tz: &course_tz,
            me: viewer,
            is_student,
            can_view,
            can_add,
            can_edit,
            can_delete,
            can_direct_share: ctx.can("direct_share"),
            can_manage_speed_grader,
            horizon_course,
            discussion_checkpoints_enabled: discussion_checkpoints,
            peer_review_alloc_enabled: peer_review_alloc,
            assignments_2_student_enabled,
            additional_speedgrader_links,
            commons_new_quizzes,
            create_external_apps_side_tray_overrides: create_ext_tray,
            rqd_check_extra,
            modules_perf_active,
            total_modules_count: modules.len(),
            viewable_module_ids: &mod_id_set,
            menu_tools: &menu_tools,
            data: &frag_data,
        };

        let can_add_or_edit = can_add || can_edit;
        let (wiki_pages, folders, quizzes, quizzes_has_both, asg_groups, asgs, discussions, default_new_tab) =
            if can_add_or_edit {
                let wp = mhdb::dialog_wiki_pages(pool, cid).await?;
                let mut fl = mhdb::dialog_folders(pool, cid).await?;
                if fl.is_empty() {
                    let _ = canvas_db::files_store::get_or_create_root_folder(
                        pool,
                        "Course",
                        cid,
                        course_row.root_account_id,
                        now,
                    )
                    .await?;
                    fl = mhdb::dialog_folders(pool, cid).await?;
                }
                let (qz, qz_both) = mhdb::dialog_combined_active_quizzes(pool, cid).await?;
                let ag = mhdb::dialog_assignment_groups(pool, cid).await?;
                let asg = mhdb::dialog_assignments(pool, cid).await?;
                let dt = mhdb::dialog_discussions(pool, cid).await?;
                let dnt = mhdb::user_pref_bool(pool, me, "module_links_default_new_tab").await?;
                (wp, fl, qz, qz_both, ag, asg, dt, dnt)
            } else {
                (vec![], vec![], vec![], false, vec![], vec![], vec![], false)
            };

        let mut pad = [0u8; canvas_core::csrf::TOKEN_LEN];
        getrandom::fill(&mut pad).expect("OS randomness");
        let csrf_masked = canvas_core::csrf::mask(&req.ctx.csrf.token, pad);

        let show_teacher_only_id = cs
            .word("show_teacher_only_module_id")
            .and_then(|s| s.parse::<i64>().ok());
        let show_student_only_id = cs
            .word("show_student_only_module_id")
            .and_then(|s| s.parse::<i64>().ok());

        let html = render_classic_content_next(&ClassicContentArgs {
            fc: &fc,
            origin: &base_url,
            include_csrf: req.ctx.csrf.protect,
            modules_all: &modules,
            modules_to_show: &modules_to_show,
            items_by_mod: &items_by_mod,
            can_view_grades,
            can_add_assignments: ctx.can("manage_assignments_add"),
            allow_web_export,
            allow_menu_tools,
            last_web_export,
            progress_id,
            instui_header,
            feature_teacher_mod_sel,
            feature_student_mod_sel,
            show_teacher_only_id,
            show_student_only_id,
            new_quizzes_enabled,
            new_quizzes_by_default,
            // `_select_content_dialog`: horizon courses always pick New Quizzes
            newquizzes_engine_selected: horizon_course.then_some("true"),
            csrf_token: &csrf_masked,
            default_new_tab,
            wiki_pages: &wiki_pages,
            folders: &folders,
            quizzes: &quizzes,
            quizzes_has_both,
            asg_groups: &asg_groups,
            asgs: &asgs,
            discussions: &discussions,
            menu_tools_raw: &menu_tools_raw,
        })?;

        let mut jb = vec![
            "context_modules",
            "module_student_view_peer_reviews",
            "module_dnd",
        ];
        if !instui_header {
            jb.push("context_modules_publish_menu");
        }
        jb.push("context_modules_publish_icon");
        if can_add_or_edit {
            jb.push("select_content_dialog");
        }

        let mut cb = vec!["content_next", "context_modules2", "react_files", "context_modules"];
        if can_add_or_edit {
            cb.push("select_content_dialog");
        }

        let kb = (!prefers_no_kb).then(|| crate::i18n::resolve(MODULES_KEYBOARD_NAV_HTML, &shell.locale).expect("keyboard navigation translations"));
        let page_title = if course_name.is_empty() {
            "Course Modules".to_string()
        } else {
            format!("Course Modules: {course_name}")
        };
        (Some(page_title), jb, cb, html, kb)
    };

    if course_home {
        return Ok(IndexOutcome::Page(
            Page {
                js_bundles,
                env,
                content,
                keyboard_navigation,
                csp,
                raw_env_paths: usage_rights_paths,
                ..Page::default()
            },
            None,
        ));
    }
    // Side effects run once the page renders (render can still fall back)
    let effects = IndexEffects {
        ensure_wiki: !use_rewrite && (can_add || can_edit) && course_row.wiki_id.is_none(),
        evaluate: is_student && !modules.is_empty(),
        log: !shell.anonymous,
        perm,
        course_row,
        modules,
        cid,
        me,
        now,
    };

    let student_view_button = (ctx.can("use_student_view") && !ctx.tab_hidden(TAB_MODULES))
        .then(|| format!("/courses/{cid}/student_view/1"));

    let mut page = ctx.page_k5_mode(shell, Page {
        title,
        js_bundles,
        css_bundles,
        env,
        body_classes: vec!["padless-content"],
        keyboard_navigation,
        crumbs: vec![Crumb::link("Modules", format!("/courses/{cid}/modules"))],
        active_tab: Some("modules".into()),
        context_in_env: true,
        content,
        student_view_button,
        csp,
        raw_env_paths: usage_rights_paths,
        ..Page::default()
    });
    // The classic ERB view prepends its two bundles to those set by K5Mode.
    if !use_rewrite && let Some(pos) = page.css_bundles.iter().position(|&name| name == "content_next") {
        page.css_bundles[..pos + 2].rotate_right(2);
    }
    Ok(IndexOutcome::Page(page, Some(effects)))
}

/// `load_modules`' progression evaluation and `log_asset_access`.
struct IndexEffects<'a> {
    ensure_wiki: bool,
    evaluate: bool,
    log: bool,
    perm: ModPerm<'a>,
    course_row: mdb::CourseRow,
    modules: Vec<mdb::ContextModuleRow>,
    cid: i64,
    me: i64,
    now: chrono::NaiveDateTime,
}

impl IndexEffects<'_> {
    async fn run(mut self, pool: &canvas_db::PgPool) -> Result<(), Fallback> {
        let IndexEffects { cid, me, now, .. } = self;
        if self.evaluate {
            let _ = super::progression::evaluate_for_modules(pool, &mut self.perm, &self.course_row, &self.modules, me, now)
                .await?;
        }
        // The classic select-content dialog caches the page list on @context.wiki.
        if self.ensure_wiki {
            canvas_db::pages_store::ensure_wiki_for_context(
                pool,
                "Course",
                cid,
                self.course_row.name.as_deref().unwrap_or_default(),
                self.course_row.root_account_id,
                now,
            )
            .await
            .map_err(Fallback::after_write)?;
        }
        // `log_asset_access` needs a user
        if self.log {
            log_modules_access(pool, cid, me, self.course_row.root_account_id, now).await?;
        }
        Ok(())
    }
}

async fn log_modules_access(
    pool: &canvas_db::PgPool,
    cid: i64,
    me: i64,
    root_account_id: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
            let mtype = mdb::user_course_membership_type(pool, cid, me)
                .await
                .map_err(Fallback::after_write)?;
            let asset_code = format!("modules:course_{cid}");
            mdb::log_asset_access(
                pool,
                me,
                "Course",
                cid,
                root_account_id,
                &asset_code,
                "modules",
                "other",
                Some("modules"),
                mtype.as_deref(),
                now,
            )
            .await.map_err(Fallback::after_write)?;
    Ok(())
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
            // Fragment endpoints check_english before building the session.
            locale: "en",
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

async fn resolve_module_show_setting(
    pool: &canvas_db::PgPool,
    perm: &mut ModPerm<'_>,
    course: &mdb::CourseRow,
    me: Option<i64>,
    has_admin_perms: bool,
) -> Result<Option<i64>, Fallback> {
    let feat_stu = perm
        .account_feature_enabled(course.account_id, "modules_student_module_selection")
        .await?;
    let feat_tea = perm
        .account_feature_enabled(course.account_id, "modules_teacher_module_selection")
        .await?;
    if !feat_stu && !feat_tea {
        return Ok(None);
    }
    let is_teacher = match me {
        Some(uid) => mhdb::user_has_been_teacher(pool, course.id, uid).await?,
        None => false,
    };
    let cs = Settings::parse(course.settings.as_deref());
    let val = if feat_tea && is_teacher {
        cs.word("show_teacher_only_module_id")
            .and_then(|s| s.parse::<i64>().ok())
    } else if feat_stu && !has_admin_perms {
        cs.word("show_student_only_module_id")
            .and_then(|s| s.parse::<i64>().ok())
    } else {
        Some(0)
    };
    Ok(val.filter(|&v| v != 0))
}

pub(crate) async fn load_mod_perm_from_req<'a>(
    req: &'a Req,
    shell: &Shell,
    course_id: i64,
) -> Result<ModPerm<'a>, Fallback> {
    let app = &req.ctx.app;
    let pool = app.db.default_pool();
    let scope = GroupScope {
        users: vec![UserId(shell.user.id)],
        accounts: vec![AccountId(shell.site_admin), AccountId(shell.root.id)],
        courses: vec![CourseId(course_id)],
        ..Default::default()
    };
    let facts = load_groups(pool, &scope).await?;
    Ok(ModPerm {
        facts,
        flags: PolicyFlags::new(&app.flags),
        env: FlagEnv {
            pool,
            registry: &app.flags,
            site_admin_id: Some(shell.site_admin),
            domain_root_account_id: Some(shell.root.id),
            local: app.test_mode,
        },
        now: req.ctx.clock.now_naive(),
    })
}

pub(crate) async fn visible_tags_for_course(
    pool: &canvas_db::PgPool,
    perm: &mut ModPerm<'_>,
    course: &mdb::CourseRow,
    user_id: Option<i64>,
    visible_mod_ids: &HashSet<i64>,
) -> Result<Vec<mdb::ContentTagRow>, Fallback> {
    let cid = CourseId(course.id);
    let me = user_id.map(UserId);
    let view_unpub = perm
        .ask(|p| p.grants(&p.facts.courses[&cid], me, "view_unpublished_items"))
        .await?;
    let mut tags = mdb::course_context_module_tags(pool, course.id, view_unpub).await?;
    tags.retain(|t| t.context_module_id.is_some_and(|mid| visible_mod_ids.contains(&mid)));
    if let Some(da_users) = da_filter_user_ids(pool, perm, course, user_id, view_unpub).await? {
        super::progression::filter_tags_for_da(pool, course.id, &da_users, &mut tags, false)
            .await?;
    }
    Ok(tags)
}

pub(crate) async fn build_module_file_details(
    pool: &canvas_db::PgPool,
    visible_tags: &[mdb::ContentTagRow],
) -> Result<Value, Fallback> {
    let att_tags: Vec<&mdb::ContentTagRow> = visible_tags
        .iter()
        .filter(|t| t.content_type_str() == "Attachment")
        .collect();
    if att_tags.is_empty() {
        return Ok(json!({}));
    }
    let att_ids: Vec<i64> = mdb::uniq_i64(att_tags.iter().filter_map(|t| t.content_id));
    let atts = mdb::attachments_meta(pool, &att_ids).await?;
    let folder_ids: Vec<i64> = mdb::uniq_i64(atts.values().filter_map(|a| a.folder_id));
    let folders: HashMap<i64, mhdb::FolderStateRow> = mhdb::folders_by_ids(pool, &folder_ids)
        .await?
        .into_iter()
        .map(|f| (f.id, f))
        .collect();

    let mut out = Map::new();
    for tag in att_tags {
        let Some(cid) = tag.content_id else {
            continue;
        };
        let Some(att) = atts.get(&cid) else {
            continue;
        };
        let folder = att.folder_id.and_then(|fid| folders.get(&fid));
        let locked = att.locked == Some(true) || folder.is_some_and(|f| f.locked == Some(true));
        let hidden = att.file_state.as_deref() == Some("hidden")
            || folder.is_some_and(|f| f.hidden == Some(true));
        let mut details = Map::new();
        // `details[:usage_rights] = attachment.usage_rights`, with its JSON root
        if let Some(raw) = att.usage_rights_json.as_deref() {
            let ur: Value = serde_json::from_str(raw).map_err(crate::api::raised::db_err)?;
            details.insert("usage_rights".into(), json!({ "usage_rights": ur }));
        }
        if locked {
            details.insert("locked".into(), Value::Bool(true));
        }
        if hidden {
            details.insert("hidden".into(), Value::Bool(true));
        }
        if let Some(dn) = att.display_name.as_deref() {
            details.insert("display_name".into(), Value::String(dn.to_string()));
        }
        if let Some(u) = att.unlock_at {
            details.insert("unlock_at".into(), ser_time(Some(u)));
        }
        if let Some(l) = att.lock_at {
            details.insert("lock_at".into(), ser_time(Some(l)));
        }
        out.insert(
            tag.id.to_string(),
            json!({
                "id": tag.id,
                "content_id": tag.content_id,
                "content_details": Value::Object(details),
                "module_id": tag.context_module_id,
            }),
        );
    }
    Ok(Value::Object(out))
}

pub(crate) fn datetime_string_in(
    dt: chrono::NaiveDateTime,
    now: chrono::NaiveDateTime,
    tz: &crate::routes::calendar::tz::CalTz,
) -> String {
    use chrono::{Datelike, Timelike};
    let dt = tz.utc_to_local(dt);
    let now = tz.utc_to_local(now);
    let date_part = if dt.year() == now.year() {
        dt.format("%b %-d").to_string()
    } else {
        dt.format("%b %-d, %Y").to_string()
    };
    let time_part = if dt.minute() == 0 {
        dt.format("%-l%P").to_string()
    } else {
        dt.format("%-l:%M%P").to_string()
    };
    format!("{date_part} at {}", time_part.trim())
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
    } else if !cm.active() || cm.unlock_at.is_some_and(|u| u > now) {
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
    } else if let Some(unlock) = cm.unlock_at.filter(|time| *time > now) {
        let zone = crate::time_parse::request_zone(&req.ctx).await?;
        let time = datetime_string_event(locale, zone.utc_to_local(unlock), zone.utc_to_local(now));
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
