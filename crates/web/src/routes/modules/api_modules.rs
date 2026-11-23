//! `ContextModulesApiController` (`/api/v1/courses/:course_id/modules*`):
//! - `index` (329 reqs), `show` (32), `create` (8), `update` (27), `destroy` (3),
//!   `batch_update` (25), `duplicate` (12), `relock`.

use std::collections::HashMap;

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_db::modules_rows as mdb;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};
use canvas_serializers::assignment::AssignmentView;
use canvas_serializers::context_module::{
    ModuleArgs, ModuleNeed, ModuleRows, ModuleView, matches_search_term,
};
use canvas_serializers::View;
use chrono::NaiveDateTime;
use serde_json::{Map, Value};

use super::{
    ModPerm, Outcome, accept_language, bad_request_msg, check_english, da_filter_user_ids,
    encryption_key, find_course, find_student, is_horizon_course, is_token_request,
    jwt_encryption_key, map_unported, modules_visible_to, not_found_msg, parse_id,
    progression_is_outdated, require_user, ruby_array, unauthorized,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page};

pub(crate) async fn index(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| index_action(call, course, lang)).await
}

pub(crate) async fn show(
    State(app): State<AppState>,
    Path((course, module_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| show_action(call, course, module_id, lang)).await
}

pub(crate) async fn create(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| create_action(call, course, lang)).await
}

pub(crate) async fn update(
    State(app): State<AppState>,
    Path((course, module_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| update_action(call, course, module_id, lang)).await
}

pub(crate) async fn destroy(
    State(app): State<AppState>,
    Path((course, module_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| destroy_action(call, course, module_id, lang)).await
}

pub(crate) async fn batch_update(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| batch_update_action(call, course, lang)).await
}

pub(crate) async fn duplicate(
    State(app): State<AppState>,
    Path((course, module_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| duplicate_action(call, course, module_id, lang)).await
}

pub(crate) async fn relock(
    State(app): State<AppState>,
    Path((_course, _module_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, |_call| async {
        Err(Fallback("relock_progressions delayed job"))
    })
    .await
}

async fn index_action(call: Call, raw_course: String, lang: Option<String>) -> Outcome {
    if call.ctx.login.is_none() {
        // `ContextModulesApiController` requires user unless allow_public_horizon_access
        if let Ok(Ok(c)) = find_course(&call, &raw_course).await {
            if c.horizon_course == Some(true) {
                return Err(Fallback("public horizon modules index"));
            }
        }
        return Ok(call.error(ApiError::Unauthenticated));
    }
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    if is_token_request(&call) {
        // `log_api_asset_access(["modules", @context], "modules", "other")` writes asset_user_accesses
        // Only runs when authenticated with API token
        return Err(Fallback("log_api_asset_access"));
    }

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

    let student = match find_student(&call, &mut perm, &course).await? {
        Ok(s) => s,
        Err(res) => return Ok(res),
    };
    let can_read = perm
        .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], me.map(UserId), "read"))
        .await?;
    if !can_read {
        return Ok(unauthorized(&call));
    }

    let target_user = student.or(me);
    let includes = ruby_array(&call.params, "include");
    let inc_items = includes.iter().any(|s| s == "items");
    let inc_details = includes.iter().any(|s| s == "content_details");
    let inc_durations = includes.iter().any(|s| s == "estimated_durations");
    let search_term = call.params.get("search_term").filter(|s| !s.is_empty());

    // SearchTermHelper.validate_search_term rejects <2 chars or >255 chars? Wait: handle short terms in Rails
    if let Some(st) = search_term {
        if st.chars().count() < 2 || st.chars().count() > 255 {
            return Err(Fallback("search_term validation"));
        }
    }

    let mut mods = modules_visible_to(pool, &mut perm, &course, target_user).await?;
    if !inc_items {
        if let Some(st) = search_term {
            mods.retain(|m| m.name.as_deref().is_some_and(|n| matches_search_term(n, st)));
        }
    }

    let page = Page::from_params(&call.params, mods.len())
        .ok_or(Fallback("context_modules_api invalid page"))?;
    let page_mods = page.slice(&mods);
    let base_url = format!("{}/api/v1/courses/{raw_course}/modules", call.origin);
    let link = page.link_header(&base_url, &call.params);

    let now = call.ctx.clock.now_naive();
    let page_mod_ids: Vec<i64> = page_mods.iter().map(|m| m.id).collect();

    // If `@student` is set, verify progressions exist and are not outdated (otherwise `evaluate_for` writes)
    let mut progs_by_mod: HashMap<i64, mdb::ProgressionRow> = HashMap::new();
    if let Some(sid) = student {
        if !page_mod_ids.is_empty() {
            let progs = mdb::progressions_for_user(pool, sid, &page_mod_ids).await?;
            for p in progs {
                if let Some(mid) = p.context_module_id {
                    progs_by_mod.insert(mid, p);
                }
            }
            for m in page_mods {
                let Some(p) = progs_by_mod.get(&m.id) else {
                    return Err(Fallback("progression evaluation write"));
                };
                if progression_is_outdated(p, m, now) {
                    return Err(Fallback("progression evaluation write"));
                }
            }
        }
    }

    let da_users = da_filter_user_ids(pool, &mut perm, &course, target_user, false).await?;
    let need = ModuleNeed {
        course_id: course.id,
        modules: page_mod_ids.clone(),
        tags: vec![],
        viewer: target_user,
        include_content_details: inc_items && inc_details,
        include_estimated_durations: inc_durations,
        load_module_tags: true,
        include_unpublished_tags: true,
        filter_da: da_users.is_some(),
        da_user_ids: da_users.unwrap_or_default(),
    };
    let domain_root = call.ctx.domain_root_account.id;
    let mrows = ModuleRows::load(pool, &need, domain_root, now).await?;

    let (mut gscope, cw_scope) = match &mrows.assignment_rows {
        Some(ar) => ar.policy_scopes(target_user, domain_root),
        None => (GroupScope::default(), Default::default()),
    };
    if let Some(u) = target_user {
        gscope.users.push(UserId(u));
    }
    if let Some(u) = me {
        gscope.users.push(UserId(u));
    }
    gscope.courses.push(CourseId(course.id));
    let mut ser_perm = ModPerm::load(
        &call,
        gscope,
        mrows.assignment_rows.as_ref().map(|_| &cw_scope),
        &page_mod_ids,
        &[],
    )
    .await?;

    let can_view_published = ser_perm
        .ask(|p| {
            p.grants(
                &p.facts.courses[&CourseId(course.id)],
                target_user.map(UserId),
                "read_as_admin",
            )
        })
        .await?;
    let is_horizon = is_horizon_course(&ser_perm, &course).await?;
    let frame_ext = call.params.boolean("frame_external_urls");
    let enc_key = encryption_key(&call)?;
    let jwt_key = jwt_encryption_key()?;
    let origin = call.origin.clone();

    let out: Result<Vec<Value>, Fallback> = ser_perm
        .ask(|p| {
            let base_view = mrows.assignment_rows.as_ref().map(|ar| View {
                p,
                rows: &ar.base,
                viewer: target_user,
                domain_root,
                origin: &origin,
            });
            let av = mrows.assignment_rows.as_ref().zip(base_view.as_ref()).map(|(ar, v)| {
                AssignmentView {
                    view: v,
                    rows: ar,
                    encryption_key: enc_key,
                    jwt_key,
                }
            });
            let mv = ModuleView {
                p,
                rows: &mrows,
                assignment_view: av,
                viewer: target_user,
                domain_root,
                origin: &origin,
                now,
            };
            let mut list = Vec::with_capacity(page_mods.len());
            for m in page_mods {
                let res = mv
                    .module_json(&ModuleArgs {
                        module_id: m.id,
                        progression: progs_by_mod.get(&m.id),
                        includes: &includes,
                        can_view_published,
                        can_have_estimated_time: is_horizon,
                        can_have_requirement_count: is_horizon,
                        search_term: if inc_items { search_term } else { None },
                        frame_external_urls: frame_ext,
                        only: None,
                    })
                    .map_err(map_unported)?;
                if let Some(obj) = res {
                    list.push(Value::Object(obj));
                }
            }
            Ok(list)
        })
        .await?;

    Ok(api::with_link(call.json(Value::Array(out?)), &link))
}

async fn show_action(
    call: Call,
    raw_course: String,
    raw_module: String,
    lang: Option<String>,
) -> Outcome {
    if call.ctx.login.is_none() {
        if let Ok(Ok(c)) = find_course(&call, &raw_course).await {
            if c.horizon_course == Some(true) {
                return Err(Fallback("public horizon modules show"));
            }
        }
        return Ok(call.error(ApiError::Unauthenticated));
    }
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    check_english(&call, lang.as_deref(), Some(&course)).await?;
    let module_id = parse_id(&raw_module, "non-numeric module id")?;

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = ModPerm::load(&call, scope, None, &[module_id], &[]).await?;
    let student = match find_student(&call, &mut perm, &course).await? {
        Ok(s) => s,
        Err(res) => return Ok(res),
    };
    let can_read = perm
        .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], me.map(UserId), "read"))
        .await?;
    if !can_read {
        return Ok(unauthorized(&call));
    }

    let target_user = student.or(me);
    let vis_mods = modules_visible_to(pool, &mut perm, &course, target_user).await?;
    let Some(cm) = vis_mods.iter().find(|m| m.id == module_id) else {
        return Ok(call.error(ApiError::NotFound));
    };

    let now = call.ctx.clock.now_naive();
    let prog = if let Some(sid) = student {
        let progs = mdb::progressions_for_user(pool, sid, &[cm.id]).await?;
        let Some(p) = progs.into_iter().next() else {
            return Err(Fallback("progression evaluation write"));
        };
        if progression_is_outdated(&p, cm, now) {
            return Err(Fallback("progression evaluation write"));
        }
        Some(p)
    } else {
        None
    };

    let includes = ruby_array(&call.params, "include");
    let inc_items = includes.iter().any(|s| s == "items");
    let inc_details = includes.iter().any(|s| s == "content_details");
    let inc_durations = includes.iter().any(|s| s == "estimated_durations");
    let da_users = da_filter_user_ids(pool, &mut perm, &course, target_user, false).await?;

    let need = ModuleNeed {
        course_id: course.id,
        modules: vec![cm.id],
        tags: vec![],
        viewer: target_user,
        include_content_details: inc_items && inc_details,
        include_estimated_durations: inc_durations,
        load_module_tags: true,
        include_unpublished_tags: true,
        filter_da: da_users.is_some(),
        da_user_ids: da_users.unwrap_or_default(),
    };
    let domain_root = call.ctx.domain_root_account.id;
    let mrows = ModuleRows::load(pool, &need, domain_root, now).await?;

    let (mut gscope, cw_scope) = match &mrows.assignment_rows {
        Some(ar) => ar.policy_scopes(target_user, domain_root),
        None => (GroupScope::default(), Default::default()),
    };
    if let Some(u) = target_user {
        gscope.users.push(UserId(u));
    }
    if let Some(u) = me {
        gscope.users.push(UserId(u));
    }
    gscope.courses.push(CourseId(course.id));
    let mut ser_perm = ModPerm::load(
        &call,
        gscope,
        mrows.assignment_rows.as_ref().map(|_| &cw_scope),
        &[cm.id],
        &[],
    )
    .await?;

    let can_view_published = ser_perm
        .ask(|p| {
            p.grants(
                &p.facts.courses[&CourseId(course.id)],
                me.map(UserId),
                "read_as_admin",
            )
        })
        .await?;
    let is_horizon = is_horizon_course(&ser_perm, &course).await?;
    let frame_ext = call.params.boolean("frame_external_urls");
    let enc_key = encryption_key(&call)?;
    let jwt_key = jwt_encryption_key()?;
    let origin = call.origin.clone();

    let obj: Result<Map<String, Value>, Fallback> = ser_perm
        .ask(|p| {
            let base_view = mrows.assignment_rows.as_ref().map(|ar| View {
                p,
                rows: &ar.base,
                viewer: target_user,
                domain_root,
                origin: &origin,
            });
            let av = mrows.assignment_rows.as_ref().zip(base_view.as_ref()).map(|(ar, v)| {
                AssignmentView {
                    view: v,
                    rows: ar,
                    encryption_key: enc_key,
                    jwt_key,
                }
            });
            let mv = ModuleView {
                p,
                rows: &mrows,
                assignment_view: av,
                viewer: target_user,
                domain_root,
                origin: &origin,
                now,
            };
            mv.module_json(&ModuleArgs {
                module_id: cm.id,
                progression: prog.as_ref(),
                includes: &includes,
                can_view_published,
                can_have_estimated_time: is_horizon,
                can_have_requirement_count: is_horizon,
                search_term: None,
                frame_external_urls: frame_ext,
                only: None,
            })
            .map_err(map_unported)?
            .ok_or(Fallback("module_json returned nil"))
        })
        .await?;

    Ok(call.json(Value::Object(obj?)))
}

async fn create_action(call: Call, raw_course: String, lang: Option<String>) -> Outcome {
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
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
    let can_create = perm
        .ask(|p| {
            me.is_some()
                && p.grants(
                    &p.facts.courses[&CourseId(course.id)],
                    me.map(UserId),
                    "manage_course_content_add",
                )
        })
        .await?;
    if !can_create {
        return Ok(unauthorized(&call));
    }

    if !call.params.has("module") {
        return Ok(bad_request_msg(&call, "missing module parameter"));
    }
    let name = call.params.get("module[name]").unwrap_or("");
    if name.trim().is_empty() {
        return Ok(bad_request_msg(&call, "missing module name"));
    }

    // Complex create options (explicit position reordering, unlock_at parsing with TZ, prereqs, horizon requirement_count)
    if call.params.has("module[position]")
        || call.params.has("module[prerequisite_module_ids]")
        || call.params.has("module[unlock_at]")
        || call.params.has("module[requirement_count]")
    {
        return Err(Fallback("context_modules_api create complex params"));
    }
    if super::course_has_course_paces_setting(&course) {
        return Err(Fallback("context_modules_api create with course_paces"));
    }

    let req_seq = call
        .params
        .has("module[require_sequential_progress]")
        .then(|| call.params.boolean("module[require_sequential_progress]"));
    let pub_final = call.params.boolean("module[publish_final_grade]");
    let comp_events = pub_final.then_some("publish_final_grade");

    let now = call.ctx.clock.now_naive();
    let max_pos = mdb::max_module_position(pool, course.id).await?;
    let empty_prereqs = mdb::dump_prerequisites(&[]);
    let empty_reqs = mdb::dump_completion_requirements(&[]);
    let created = mdb::insert_context_module(
        pool,
        course.id,
        course.root_account_id,
        name,
        max_pos + 1,
        None,
        req_seq,
        Some(&empty_prereqs),
        Some(&empty_reqs),
        comp_events,
        None,
        now,
    )
    .await?;
    mdb::touch_course(pool, course.id, now).await?;

    render_single_module_json(&call, &course, created.id, me, now).await
}

async fn update_action(
    call: Call,
    raw_course: String,
    raw_module: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    check_english(&call, lang.as_deref(), Some(&course)).await?;
    let module_id = parse_id(&raw_module, "non-numeric module id")?;

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let mods = mdb::context_modules_by_ids(pool, &[module_id]).await?;
    let Some(cm) = mods
        .into_iter()
        .find(|m| m.context_id == course.id && m.context_type == "Course" && !m.deleted())
    else {
        return Ok(call.error(ApiError::NotFound));
    };

    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = ModPerm::load(&call, scope, None, &[cm.id], &[]).await?;
    let can_update = perm
        .ask(|p| p.grants(p.context_module(cm.id), me.map(UserId), "update"))
        .await?;
    if !can_update {
        return Ok(unauthorized(&call));
    }

    if !call.params.has("module") {
        return Ok(bad_request_msg(&call, "missing module parameter"));
    }

    // Hand all module updates with progression/publish/position/prereq side effects to Rails
    Err(Fallback("context_modules_api update side effects"))
}

async fn destroy_action(
    call: Call,
    raw_course: String,
    raw_module: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    check_english(&call, lang.as_deref(), Some(&course)).await?;
    let module_id = parse_id(&raw_module, "non-numeric module id")?;

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let mods = mdb::context_modules_by_ids(pool, &[module_id]).await?;
    let Some(cm) = mods
        .into_iter()
        .find(|m| m.context_id == course.id && m.context_type == "Course" && !m.deleted())
    else {
        return Ok(call.error(ApiError::NotFound));
    };

    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = ModPerm::load(&call, scope, None, &[cm.id], &[]).await?;
    let can_delete = perm
        .ask(|p| p.grants(p.context_module(cm.id), me.map(UserId), "delete"))
        .await?;
    if !can_delete {
        return Ok(unauthorized(&call));
    }

    // `ContextModule#destroy` enqueues `update_downstreams` delayed job + SubmissionLifecycleManager
    Err(Fallback("context_module destroy delayed job"))
}

async fn batch_update_action(call: Call, raw_course: String, lang: Option<String>) -> Outcome {
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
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
    let allowed = perm
        .ask(|p| {
            p.grants(
                &p.facts.courses[&CourseId(course.id)],
                me.map(UserId),
                "manage_course_content_edit",
            )
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let event = call.params.get("event").unwrap_or("");
    if event.is_empty() {
        return Ok(bad_request_msg(&call, "need to specify event"));
    }
    if !matches!(event, "publish" | "unpublish" | "delete") {
        return Ok(bad_request_msg(&call, "invalid event"));
    }
    let raw_ids = ruby_array(&call.params, "module_ids");
    if raw_ids.is_empty() {
        return Ok(bad_request_msg(&call, "must specify module_ids[]"));
    }
    let mut parsed_ids = Vec::with_capacity(raw_ids.len());
    for raw in &raw_ids {
        parsed_ids.push(parse_id(raw, "non-numeric module_ids")?);
    }
    let existing = mdb::context_modules_by_ids(pool, &parsed_ids).await?;
    let found: Vec<i64> = existing
        .into_iter()
        .filter(|m| m.context_id == course.id && m.context_type == "Course" && !m.deleted())
        .map(|m| m.id)
        .collect();
    if found.is_empty() {
        return Ok(not_found_msg(&call, "no modules found"));
    }

    // Actual batch publish/unpublish/delete may enqueue Progress/delayed jobs and touch submissions
    Err(Fallback("batch_update_context_modules job/side effects"))
}

async fn duplicate_action(
    call: Call,
    raw_course: String,
    raw_module: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    check_english(&call, lang.as_deref(), Some(&course)).await?;
    let module_id = parse_id(&raw_module, "non-numeric module_id")?;

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = ModPerm::load(&call, scope, None, &[module_id], &[]).await?;
    let allowed = perm
        .ask(|p| {
            p.grants(
                &p.facts.courses[&CourseId(course.id)],
                me.map(UserId),
                "manage_course_content_add",
            )
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let vis = modules_visible_to(pool, &mut perm, &course, me).await?;
    if !vis.iter().any(|m| m.id == module_id) {
        return Ok(call.error(ApiError::NotFound));
    }

    Err(Fallback("context_modules_api duplicate deep copy"))
}

pub(crate) async fn render_single_module_json(
    call: &Call,
    course: &mdb::CourseRow,
    module_id: i64,
    viewer: Option<i64>,
    now: NaiveDateTime,
) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    let domain_root = call.ctx.domain_root_account.id;
    let need = ModuleNeed {
        course_id: course.id,
        modules: vec![module_id],
        tags: vec![],
        viewer,
        include_content_details: false,
        include_estimated_durations: false,
        load_module_tags: true,
        include_unpublished_tags: true,
        filter_da: false,
        da_user_ids: vec![],
    };
    let mrows = ModuleRows::load(pool, &need, domain_root, now).await?;
    let scope = GroupScope {
        users: viewer.into_iter().map(UserId).collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut ser_perm = ModPerm::load(call, scope, None, &[module_id], &[]).await?;
    let origin = call.origin.clone();
    let obj: Result<Map<String, Value>, Fallback> = ser_perm
        .ask(|p| {
            let mv = ModuleView {
                p,
                rows: &mrows,
                assignment_view: None,
                viewer,
                domain_root,
                origin: &origin,
                now,
            };
            mv.module_json(&ModuleArgs {
                module_id,
                progression: None,
                includes: &[],
                can_view_published: false,
                can_have_estimated_time: false,
                can_have_requirement_count: false,
                search_term: None,
                frame_external_urls: false,
                only: None,
            })
            .map_err(map_unported)?
            .ok_or(Fallback("module_json returned nil"))
        })
        .await?;
    Ok(call.json(Value::Object(obj?)))
}
