//! `ContextModulesController` web actions:
//! - `toggle_collapse` (350 reqs), `toggle_collapse_all` (41 reqs)
//! - `progressions` (297 reqs)
//! - `item_redirect` (30 reqs), `module_redirect` (3 reqs)
//! - `show`, `create`, `update`, `destroy`, `add_item`, `update_item`, `remove_item`, `reorder`, `reorder_items`

use std::collections::HashMap;

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::modules_rows::{self as mdb, ProgressionRow, uniq_i64};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};
use canvas_serializers::time;
use serde_json::{Map, Value, json};

use super::{
    ModPerm, Outcome, accept_header, accept_language, check_english, find_course,
    modules_visible_to, no_content, parse_id, redirect_302,
    require_web_user, wants_json, web_json, web_status_json, web_unauthorized, web_unauthorized_in,
};
use super::web_writes;
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};
use crate::page::error_pages::ErrorAt;

pub(crate) async fn show_module(
    State(app): State<AppState>,
    Path((course, module_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let accept = accept_header(&req);
    api::serve(app, req, move |call| {
        show_module_action(call, course, module_id, lang, accept)
    })
    .await
}

pub(crate) async fn create_module(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let accept = accept_header(&req);
    api::serve_json(app, req, move |call| {
        web_writes::create_module_action(call, course, lang, accept)
    })
    .await
}

pub(crate) async fn module_post(
    State(app): State<AppState>,
    Path((course, module_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let accept = accept_header(&req);
    api::serve_json(app, req, move |call| {
        web_writes::module_method_override_action(call, course, module_id, lang, accept)
    })
    .await
}

pub(crate) async fn item_post(
    State(app): State<AppState>,
    Path((course, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let accept = accept_header(&req);
    api::serve_json(app, req, move |call| {
        web_writes::item_method_override_action(call, course, id, lang, accept)
    })
    .await
}

pub(crate) async fn update_module(
    State(app): State<AppState>,
    Path((course, module_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let accept = accept_header(&req);
    api::serve_json(app, req, move |call| {
        web_writes::update_module_action(call, course, module_id, lang, accept)
    })
    .await
}

pub(crate) async fn destroy_module(
    State(app): State<AppState>,
    Path((course, module_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let accept = accept_header(&req);
    api::serve(app, req, move |call| {
        destroy_module_action(call, course, module_id, lang, accept)
    })
    .await
}

pub(super) async fn destroy_module_action(
    call: Call,
    raw_course: String,
    raw_module: String,
    lang: Option<String>,
    accept: Option<String>,
) -> Outcome {
    require_web_user(&call)?;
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
    let is_json = wants_json(accept.as_deref());
    if !can_delete {
        return web_unauthorized_in(&call, is_json, course.id);
    }
    let now = call.ctx.clock.now_naive();
    let deleted = super::api_modules::destroy_module_db(&call, &course, &cm, me, now).await?;
    if !is_json {
        let loc = format!("{}/courses/{}/modules", call.origin, course.id);
        return redirect_302(&loc, true);
    }
    Ok(web_json(
        &call,
        context_module_as_json(&deleted).map_err(crate::api::Fallback::after_write)?,
    ))
}

pub(crate) async fn add_item(
    State(app): State<AppState>,
    Path((course, module_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let accept = accept_header(&req);
    api::serve_json(app, req, move |call| {
        super::add_item::add_item_action(call, course, module_id, lang, accept)
    })
    .await
}

pub(crate) async fn update_item(
    State(app): State<AppState>,
    Path((course, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let accept = accept_header(&req);
    api::serve_json(app, req, move |call| {
        super::update_item::update_item_action(call, course, id, lang, accept)
    })
    .await
}

pub(crate) async fn remove_item(
    State(app): State<AppState>,
    Path((course, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| remove_item_action(call, course, id, lang)).await
}

pub(super) async fn remove_item_action(
    call: Call,
    raw_course: String,
    raw_id: String,
    lang: Option<String>,
) -> Outcome {
    require_web_user(&call)?;
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    check_english(&call, lang.as_deref(), Some(&course)).await?;
    let tag_id = parse_id(&raw_id, "non-numeric item id")?;
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let tags = mdb::content_tags_by_ids(pool, &[tag_id]).await?;
    let Some(tag) = tags.into_iter().find(|t| {
        t.context_id == course.id
            && t.context_type == "Course"
            && t.tag_type.as_deref() == Some("context_module")
            && !t.deleted()
    }) else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(cm_id) = tag.context_module_id else {
        return Ok(call.error(ApiError::NotFound));
    };
    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = ModPerm::load(&call, scope, None, &[cm_id], &[tag.id]).await?;
    let can_update = perm
        .ask(|p| p.grants(p.context_module(cm_id), me.map(UserId), "update"))
        .await?;
    if !can_update {
        return web_unauthorized_in(&call, true, course.id);
    }
    let now = call.ctx.clock.now_naive();
    let deleted = super::api_items::destroy_tag_db(&call, &course, cm_id, &tag, me, now).await?;
    let quiz_lti = if deleted.content_type_str() == "Assignment" {
        if let Some(cid) = deleted.content_id {
            let m = mdb::assignments_basic_meta(pool, &[cid]).await?;
            m.get(&cid).is_some_and(|a| a.quiz_lti)
        } else {
            false
        }
    } else {
        false
    };
    Ok(web_json(&call, content_tag_as_json(&deleted, quiz_lti)?))
}

pub(crate) async fn reorder_items(
    State(app): State<AppState>,
    Path((course, module_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let accept = accept_header(&req);
    api::serve_json(app, req, move |call| {
        web_writes::reorder_items_action(call, course, module_id, lang, accept)
    })
    .await
}

pub(crate) async fn reorder_modules(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let accept = accept_header(&req);
    api::serve_json(app, req, move |call| {
        web_writes::reorder_modules_action(call, course, lang, accept)
    })
    .await
}

pub(crate) async fn toggle_collapse(
    State(app): State<AppState>,
    Path((course, module_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let accept = accept_header(&req);
    api::serve_json(app, req, move |call| {
        toggle_collapse_action(call, course, module_id, lang, accept)
    })
    .await
}

pub(crate) async fn toggle_collapse_all(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        toggle_collapse_all_action(call, course, lang)
    })
    .await
}

pub(crate) async fn progressions(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let accept = accept_header(&req);
    if !wants_json(accept.as_deref()) {
        return super::html_views::progressions_html(State(app), Path(course), req).await;
    }
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        progressions_action(call, course, lang, true)
    })
    .await
}

pub(crate) async fn progressions_json(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| progressions_action(call, course, lang, true)).await
}

pub(crate) async fn item_redirect(
    State(app): State<AppState>,
    Path((course, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    // ExternalUrl tags render `url_show`, an HTML page.
    if let Ok(tag_id) = id.parse::<i64>() {
        let pool = app.db.default_pool();
        if let Ok(tags) = mdb::content_tags_by_ids(pool, &[tag_id]).await {
            if tags.iter().any(|t| t.content_type_str() == "ExternalUrl" && !t.deleted()) {
                return crate::page::serve(app, req, move |r| {
                    super::html_views::external_url_page(r, course, id)
                })
                .await;
            }
            // `ContextExternalTool` tags render the LTI launch page.
            if tags.iter().any(|t| t.content_type_str() == "ContextExternalTool" && !t.deleted()) {
                return crate::page::serve(app, req, move |r| {
                    super::html_views::external_tool_item_page(r, course, id)
                })
                .await;
            }
        }
    }
    let lang = accept_language(&req);
    api::serve(app, req, move |call| item_redirect_action(call, course, id, lang)).await
}

pub(crate) async fn module_redirect_first(
    State(app): State<AppState>,
    Path((course, module_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let headers = req.headers().clone();
    api::serve(app, req, move |call| {
        module_redirect_action(call, course, module_id, false, lang, headers)
    })
    .await
}

pub(crate) async fn module_redirect_last(
    State(app): State<AppState>,
    Path((course, module_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let headers = req.headers().clone();
    api::serve(app, req, move |call| {
        module_redirect_action(call, course, module_id, true, lang, headers)
    })
    .await
}

async fn show_module_action(
    call: Call,
    raw_course: String,
    raw_module: String,
    lang: Option<String>,
    accept: Option<String>,
) -> Outcome {
    require_web_user(&call)?;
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
    let can_read = perm
        .ask(|p| p.grants(p.context_module(cm.id), me.map(UserId), "read"))
        .await?;
    if !can_read {
        return web_unauthorized_in(&call, false, course.id);
    }

    if !wants_json(accept.as_deref()) {
        let loc = format!("{}/courses/{}/modules#module_{}", call.origin, course.id, cm.id);
        return redirect_302(&loc, true);
    }

    render_visible_tags_json(&call, pool, &mut perm, &course, cm.id, me).await
}

async fn render_visible_tags_json(
    call: &Call,
    pool: &canvas_db::PgPool,
    perm: &mut ModPerm<'_>,
    course: &mdb::CourseRow,
    module_id: i64,
    user_id: Option<i64>,
) -> Outcome {
    let is_teacher = perm
        .ask(|p| p.grants(p.context_module(module_id), user_id.map(UserId), "read_as_admin"))
        .await?;
    let mut tags = mdb::context_module_tags_for_modules(pool, &[module_id], is_teacher).await?;
    if !is_teacher {
        if let Some(da_users) =
            super::da_filter_user_ids(pool, perm, course, user_id, false).await?
        {
            super::progression::filter_tags_for_da(pool, course.id, &da_users, &mut tags, false)
                .await?;
        }
    }
    let asg_ids = uniq_i64(
        tags.iter()
            .filter(|t| t.content_type_str() == "Assignment")
            .filter_map(|t| t.content_id),
    );
    let asgs = mdb::assignments_basic_meta(pool, &asg_ids).await?;
    let mut out = Vec::with_capacity(tags.len());
    for t in &tags {
        let quiz_lti = t.content_type_str() == "Assignment"
            && t.content_id
                .and_then(|cid| asgs.get(&cid))
                .is_some_and(|a| a.quiz_lti);
        out.push(content_tag_as_json(t, quiz_lti)?);
    }
    Ok(web_json(call, Value::Array(out)))
}

/// `ContextModulesController#toggle_collapse` (350 reqs).
async fn toggle_collapse_action(
    call: Call,
    raw_course: String,
    raw_module: String,
    lang: Option<String>,
    accept: Option<String>,
) -> Outcome {
    require_web_user(&call)?;
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    check_english(&call, lang.as_deref(), Some(&course)).await?;
    let module_id = parse_id(&raw_module, "non-numeric context_module_id")?;

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = ModPerm::load(&call, scope, None, &[module_id], &[]).await?;
    let can_read = perm
        .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], me.map(UserId), "read"))
        .await?;
    if !can_read {
        return web_unauthorized_in(&call, false, course.id);
    }

    if !call.params.has("collapse") {
        return Ok(no_content());
    }
    let should_collapse = call.params.boolean("collapse");

    let vis_mods = modules_visible_to(pool, &mut perm, &course, me).await?;
    let Some(cm) = vis_mods.iter().find(|m| m.id == module_id) else {
        return Ok(call.error(ApiError::NotFound));
    };

    let uid = me.expect("require_web_user returned without a login");
    let now = call.ctx.clock.now_naive();

    let updated = match super::progression::evaluate_for(pool, &mut perm, &course, cm, uid, now).await? {
        Some(existing) => {
            if existing.collapsed == Some(should_collapse) {
                Some(existing)
            } else {
                let p = mdb::update_progression_collapsed(pool, existing.id, should_collapse, now).await?;
                mdb::touch_user(pool, uid, now).await?;
                Some(p)
            }
        }
        None => None,
    };

    if !wants_json(accept.as_deref()) {
        let loc = format!("{}/courses/{}/modules", call.origin, course.id);
        return redirect_302(&loc, true);
    }

    if should_collapse {
        return match updated {
            Some(p) => Ok(web_json(&call, progression_as_json(&p)?)),
            None => Ok(web_json(
                &call,
                json!({
                    "context_module_progression": {
                        "id": null,
                        "context_module_id": null,
                        "user_id": null,
                        "requirements_met": [],
                        "workflow_state": "locked",
                        "created_at": null,
                        "updated_at": null,
                        "collapsed": true,
                        "current_position": null,
                        "completed_at": null,
                        "current": null,
                        "lock_version": 0,
                        "evaluated_at": null,
                        "incomplete_requirements": [],
                        "root_account_id": null
                    }
                }),
            )),
        };
    }

    // Expanding: render visible content_tags as Rails `ContentTag#as_json` array
    render_visible_tags_json(&call, pool, &mut perm, &course, cm.id, Some(uid))
        .await
        .map_err(Fallback::after_write)
}

/// `ContextModulesController#toggle_collapse_all` (41 reqs).
async fn toggle_collapse_all_action(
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
    let can_read = perm
        .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], me.map(UserId), "read"))
        .await?;
    if !can_read {
        return web_unauthorized_in(&call, false, course.id);
    }

    if !call.params.has("collapse") {
        return Ok(no_content());
    }
    let should_collapse = call.params.boolean("collapse");
    let vis_mods = modules_visible_to(pool, &mut perm, &course, me).await?;
    if vis_mods.is_empty() {
        return Ok(no_content());
    }

    let uid = me.expect("require_web_user returned without a login");
    let now = call.ctx.clock.now_naive();
    let mut touched = false;
    for m in &vis_mods {
        if let Some(p) = super::progression::evaluate_for(pool, &mut perm, &course, m, uid, now).await? {
            if p.collapsed != Some(should_collapse) {
                mdb::update_progression_collapsed(pool, p.id, should_collapse, now).await?;
                touched = true;
            }
        }
    }
    if touched {
        mdb::touch_user(pool, uid, now).await?;
    }
    Ok(no_content())
}

/// `ContextModulesController#progressions` (297 reqs).
async fn progressions_action(
    call: Call,
    raw_course: String,
    lang: Option<String>,
    is_json: bool,
) -> Outcome {
    if !is_json {
        return Err(Fallback("context_modules#progressions HTML view"));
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
    let (can_read, can_view_grades, is_student) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            (
                p.grants(c, me.map(UserId), "read"),
                p.grants(c, me.map(UserId), "view_all_grades"),
                p.grants(c, me.map(UserId), "participate_as_student"),
            )
        })
        .await?;
    if !can_read {
        return web_unauthorized_in(&call, is_json, course.id);
    }

    let modules_perf = perm
        .account_feature_enabled(course.account_id, "modules_perf")
        .await?;
    let mut active_mods = mdb::course_modules(pool, course.id, false).await?;
    if modules_perf {
        if let Some(raw_mid) = call.params.get("context_module_id") {
            let mid = parse_id(raw_mid, "non-numeric context_module_id")?;
            active_mods.retain(|m| m.id == mid);
            if active_mods.is_empty() {
                return Ok(web_status_json(&call, StatusCode::NOT_FOUND, json!([])));
            }
        }
    }

    let now = call.ctx.clock.now_naive();
    if can_view_grades {
        if let Some(raw_uid) = call.params.get("user_id") {
            let target_uid = parse_id(raw_uid, "non-numeric user_id")?;
            let enrs = mdb::student_enrollment_ids_for_user(pool, course.id, target_uid).await?;
            if enrs.is_empty() {
                return Ok(call.error(ApiError::NotFound));
            }
            let mut out = Vec::with_capacity(active_mods.len());
            for m in &active_mods {
                let p = super::progression::evaluate_for(pool, &mut perm, &course, m, target_uid, now)
                    .await?;
                match p {
                    Some(row) => out.push(progression_as_json(&row)?),
                    None => out.push(Value::Null),
                }
            }
            return Ok(web_json(&call, Value::Array(out)));
        }
        // Teacher viewing all progressions: check Course#large_roster setting
        let cs = canvas_policy::facts::Settings::parse(course.settings.as_deref());
        let is_large_roster = match cs.get("large_roster") {
            Some(_) => cs.truthy("large_roster"),
            None => perm
                .facts
                .accounts
                .get(&canvas_policy::ids::AccountId(course.root_account_id))
                .is_some_and(|a| a.settings.truthy("large_course_rosters")),
        };
        if is_large_roster {
            return Ok(web_json(&call, Value::Array(vec![])));
        }
        let mod_ids: Vec<i64> = active_mods.iter().map(|m| m.id).collect();
        let mods_by_id: HashMap<i64, &mdb::ContextModuleRow> =
            active_mods.iter().map(|m| (m.id, m)).collect();
        let progs = mdb::progressions_for_modules(pool, &mod_ids).await?;
        let mut out = Vec::with_capacity(progs.len());
        for p in progs {
            let evaluated = if let Some(cm) = p.context_module_id.and_then(|mid| mods_by_id.get(&mid)) {
                super::progression::evaluate_existing(pool, &mut perm, &course, cm, p, now).await?
            } else {
                p
            };
            out.push(progression_as_json(&evaluated)?);
        }
        return Ok(web_json(&call, Value::Array(out)));
    }

    if is_student {
        let uid = me.expect("participate_as_student needs an enrollment");
        active_mods.sort_by_key(|m| m.id);
        let mut out = Vec::with_capacity(active_mods.len());
        for m in &active_mods {
            let p = super::progression::evaluate_for(pool, &mut perm, &course, m, uid, now).await?;
            match p {
                Some(row) => out.push(progression_as_json(&row)?),
                None => out.push(Value::Null),
            }
        }
        return Ok(web_json(&call, Value::Array(out)));
    }

    // Observer / public user: module progressions don't apply, unlock_at still does
    active_mods.sort_by_key(|m| m.id);
    let out: Vec<Value> = active_mods
        .iter()
        .map(|m| {
            let state = if m.unlock_at.is_some_and(|u| u > now) {
                "locked"
            } else {
                "unlocked"
            };
            json!({
                "context_module_progression": {
                    "context_module_id": m.id,
                    "workflow_state": state,
                    "requirements_met": [],
                    "incomplete_requirements": [],
                }
            })
        })
        .collect();
    Ok(web_json(&call, Value::Array(out)))
}

/// `ContextModulesController#item_redirect` (30 reqs).
async fn item_redirect_action(
    call: Call,
    raw_course: String,
    raw_id: String,
    lang: Option<String>,
) -> Outcome {
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    check_english(&call, lang.as_deref(), Some(&course)).await?;
    let tag_id = parse_id(&raw_id, "non-numeric item id")?;

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    // `authorized_action(@context, :read)` comes before the tag's `find`
    let can_read = ModPerm::load(&call, scope.clone(), None, &[], &[])
        .await?
        .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], me.map(UserId), "read"))
        .await?;
    // Rails' anonymous login redirect here carries `set_no_cache_headers`
    let refuse = || {
        Fallback::unauthorized_at(ErrorAt { login_no_store: true, ..ErrorAt::new("Course", course.id, Some("modules")) })
    };
    if !can_read {
        return Err(refuse());
    }
    let not_found = || Fallback::not_found_at(ErrorAt::new("Course", course.id, Some("modules")));
    let tags = mdb::content_tags_by_ids(pool, &[tag_id]).await?;
    let Some(tag) = tags.into_iter().find(|t| {
        t.context_id == course.id
            && t.context_type == "Course"
            && t.tag_type.as_deref() == Some("context_module")
            && !t.deleted()
    }) else {
        return Err(not_found());
    };
    let Some(cm_id) = tag.context_module_id else {
        let msg = if tag.unpublished() {
            "undefined method 'grants_right?' for nil"
        } else {
            "undefined method 'unpublished?' for nil"
        };
        return Err(Fallback::raised("NoMethodError", msg.into()));
    };
    let mods = mdb::context_modules_by_ids(pool, &[cm_id]).await?;
    let Some(cm) = mods.into_iter().next() else {
        let msg = if tag.unpublished() {
            "undefined method 'grants_right?' for nil"
        } else {
            "undefined method 'unpublished?' for nil"
        };
        return Err(Fallback::raised("NoMethodError", msg.into()));
    };

    let mut perm = ModPerm::load(&call, scope, None, &[cm.id], &[tag.id]).await?;
    let (can_view_unpub, can_edit_asgs) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            (
                p.grants(p.context_module(cm.id), me.map(UserId), "view_unpublished_items"),
                p.grants(c, me.map(UserId), "manage_assignments_edit"),
            )
        })
        .await?;
    if (tag.unpublished() || cm.unpublished()) && !can_view_unpub {
        return Err(refuse());
    }
    let suffix = format!("?module_item_id={}", tag.id);
    let cid = tag.content_id.unwrap_or(0);
    let loc = match tag.content_type_str() {
        "Assignment" => {
            let asgs = mdb::assignments_basic_meta(pool, &[cid]).await?;
            let quiz_lti = asgs.get(&cid).is_some_and(|a| a.quiz_lti);
            let use_edit = !call.params.has("build") && can_edit_asgs && quiz_lti;
            if use_edit {
                format!(
                    "{}/courses/{}/assignments/{}/edit?module_item_id={}&quiz_lti=true",
                    call.origin, course.id, cid, tag.id
                )
            } else {
                format!("{}/courses/{}/assignments/{}{suffix}", call.origin, course.id, cid)
            }
        }
        "WikiPage" => {
            let wps = mdb::wiki_pages_meta(pool, &[cid]).await?;
            match wps.get(&cid) {
                None => format!("{}/courses/{}{suffix}", call.origin, course.id),
                Some(wp) => {
                    let site_admin = crate::site_admin::id(&call.ctx).await?;
                    let perm_links = perm
                        .account_feature_enabled(site_admin, "permanent_page_links")
                        .await?;
                    let slug = if perm_links {
                        wp.lookup_slug.as_deref().or(wp.url.as_deref()).unwrap_or("")
                    } else {
                        wp.url.as_deref().unwrap_or("")
                    };
                    format!("{}/courses/{}/pages/{slug}{suffix}", call.origin, course.id)
                }
            }
        }
        "Attachment" => format!("{}/courses/{}/files/{cid}{suffix}", call.origin, course.id),
        "Quizzes::Quiz" | "Quiz" => {
            format!("{}/courses/{}/quizzes/{cid}{suffix}", call.origin, course.id)
        }
        "DiscussionTopic" => {
            format!(
                "{}/courses/{}/discussion_topics/{cid}{suffix}",
                call.origin, course.id
            )
        }
        "Rubric" => format!("{}/courses/{}/rubrics/{cid}{suffix}", call.origin, course.id),
        "AssessmentQuestionBank" => {
            format!("{}/courses/{}/question_banks/{cid}{suffix}", call.origin, course.id)
        }
        "Lti::MessageHandler" => {
            let mid_param = call.params.get("module_item_id").map(|v| format!("module_item_id={v}&")).unwrap_or_default();
            format!(
                "{}/courses/{}/external_tools/{cid}?{mid_param}resource_link_fragment=ContentTag:{}",
                call.origin, course.id, tag.id
            )
        }
        _ => format!("{}/courses/{}/modules", call.origin, course.id),
    };
    // `reevaluate_modules_if_locked(@tag)`
    let now = call.ctx.clock.now_naive();
    if let Some(uid) = me {
        let lock = super::redirect_lock::content_locked_for(
            &mut perm,
            course.id,
            tag.content_type_str(),
            tag.content_id.unwrap_or(0),
            uid,
        )
        .await?;
        let wrote = lock.locked || !lock.created.is_empty() || !lock.touch_on_unlock.is_empty();
        if !lock.touch_on_unlock.is_empty() {
            super::redirect_lock::enqueue_touch_on_unlock(&call, &lock.touch_on_unlock).await?;
        }
        if lock.locked || !lock.created.is_empty() {
            let mods = mdb::course_modules(pool, course.id, true)
                .await
                .map_err(|e| if !lock.touch_on_unlock.is_empty() { Fallback::after_write(e) } else { e.into() })?;
            // `available_for?`'s `find_or_create_progression`
            for m in lock.created.iter().filter_map(|id| mods.iter().find(|m| m.id == *id)) {
                super::progression::find_or_create_progression(pool, &mut perm, &course, m, uid)
                    .await
                    .map_err(Fallback::after_write)?;
            }
            // locked: `@context.context_modules.active.each { |m| m.evaluate_for(@current_user) }`
            if lock.locked {
                for m in mods.iter().filter(|m| m.active()) {
                    super::progression::evaluate_for(pool, &mut perm, &course, m, uid, now)
                        .await
                        .map_err(Fallback::after_write)?;
                }
            }
        }
        // `@progression = @tag.context_module.evaluate_for(@current_user)`, uncollapsed
        let p = super::progression::evaluate_for(pool, &mut perm, &course, &cm, uid, now).await;
        let p = if wrote { p.map_err(Fallback::after_write)? } else { p? };
        if let Some(p) = p {
            if p.collapsed == Some(true) {
                // write-safety: Rails' uncollapse! finds it uncollapsed
                mdb::update_progression_collapsed(pool, p.id, false, now).await?;
            }
        }
    // write-safety-reset: me is None here, so the if-let-Some(uid) write branch did not run
    } else if tag.content_type_str() == "Quiz" {
        return Err(Fallback("item_redirect lockable content for nobody"));
    } else if let Some(touch_job) = super::redirect_lock::nobody_touches_on_unlock(
        pool,
        tag.content_type_str(),
        tag.content_id.unwrap_or(0),
        call.ctx.clock.now_naive(),
    )
    .await?
    {
        super::redirect_lock::enqueue_touch_on_unlock(&call, &[touch_job]).await?;
    }
    redirect_302(&loc, true).map_err(Fallback::after_write)
}

async fn module_redirect_action(
    call: Call,
    raw_course: String,
    raw_module: String,
    last: bool,
    lang: Option<String>,
    headers: axum::http::HeaderMap,
) -> Outcome {
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    check_english(&call, lang.as_deref(), Some(&course)).await?;
    let module_id = parse_id(&raw_module, "non-numeric context_module_id")?;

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
    let (can_read, is_teacher) = perm
        .ask(|p| {
            (
                p.grants(&p.facts.courses[&CourseId(course.id)], me.map(UserId), "read"),
                p.grants(p.context_module(cm.id), me.map(UserId), "read_as_admin"),
            )
        })
        .await?;
    if !can_read {
        return web_unauthorized_in(&call, false, course.id);
    }

    let mut tags = mdb::context_module_tags_for_modules(pool, &[cm.id], is_teacher).await?;
    if !is_teacher {
        if let Some(da_users) =
            super::da_filter_user_ids(pool, &mut perm, &course, me, false).await?
        {
            super::progression::filter_tags_for_da(pool, course.id, &da_users, &mut tags, false).await?;
        }
    }
    let non_sub: Vec<&mdb::ContentTagRow> = tags
        .iter()
        .filter(|t| t.content_type_str() != "ContextModuleSubHeader")
        .collect();
    let target = if last { non_sub.last() } else { non_sub.first() };
    let Some(&tag) = target else {
        return empty_module_redirect(&call, &headers, course.id, cm.id, cm.name.as_deref().unwrap_or(""));
    };

    item_redirect_action(call, raw_course, tag.id.to_string(), lang).await
}

/// `flash[:notice] = "There are no items in the module ..."` and a redirect to the
/// module's anchor on the modules page.
fn empty_module_redirect(
    call: &Call,
    headers: &axum::http::HeaderMap,
    course_id: i64,
    module_id: i64,
    name: &str,
) -> Outcome {
    use crate::routes::auth::session_cookie::{SessionHash, SessionVal, marshal_hash};
    let key = &call.ctx.app.cookie_key;
    let now = call.ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers(key, headers, now);
    let msg = format!("There are no items in the module \"{name}\"");
    sess.set(
        "flash",
        marshal_hash(vec![
            ("discard", SessionVal::Array(Vec::new())),
            (
                "flashes",
                marshal_hash(vec![(
                    "notice",
                    SessionVal::Str(msg.into_bytes(), canvas_core::marshal::Encoding::Utf8),
                )]),
            ),
        ]),
    );
    let target = format!("{}/courses/{course_id}/modules#module_{module_id}", call.origin);
    let mut res = crate::redirect::found(&target);
    res.headers_mut()
        .append(axum::http::header::SET_COOKIE, sess.to_set_cookie(key, now));
    Ok(res)
}

/// Serializes `ContextModuleProgression#as_json` (`include_root_in_json = true`).
fn progression_as_json(p: &ProgressionRow) -> Result<Value, Fallback> {
    let reqs_met = mdb::parse_requirements_met(p.requirements_met.as_deref()).map_err(crate::api::raised::stored_yaml)?;
    let inc_reqs = mdb::parse_incomplete_requirements(p.incomplete_requirements.as_deref()).map_err(crate::api::raised::stored_yaml)?;

    let reqs_met_json: Vec<Value> = reqs_met
        .into_iter()
        .map(|r| {
            let mut m = Map::new();
            m.insert("id".into(), r.id.into());
            m.insert("type".into(), r.kind.into());
            if let Some(ms) = r.min_score {
                if let Some(n) = serde_json::Number::from_f64(ms) {
                    m.insert("min_score".into(), Value::Number(n));
                }
            }
            if let Some(mp) = r.min_percentage {
                if let Some(n) = serde_json::Number::from_f64(mp) {
                    m.insert("min_percentage".into(), Value::Number(n));
                }
            }
            Value::Object(m)
        })
        .collect();

    let inc_reqs_json: Vec<Value> = inc_reqs
        .into_iter()
        .map(|r| {
            let mut m = Map::new();
            m.insert("id".into(), r.id.into());
            m.insert("type".into(), r.kind.into());
            if let Some(ms) = r.min_score {
                if let Some(n) = serde_json::Number::from_f64(ms) {
                    m.insert("min_score".into(), Value::Number(n));
                }
            }
            if let Some(mp) = r.min_percentage {
                if let Some(n) = serde_json::Number::from_f64(mp) {
                    m.insert("min_percentage".into(), Value::Number(n));
                }
            }
            m.insert(
                "score".into(),
                r.score
                    .and_then(serde_json::Number::from_f64)
                    .map(Value::Number)
                    .unwrap_or(Value::Null),
            );
            Value::Object(m)
        })
        .collect();

    let mut inner = Map::new();
    inner.insert("id".into(), p.id.into());
    inner.insert("context_module_id".into(), opt_val(p.context_module_id));
    inner.insert("user_id".into(), opt_val(p.user_id));
    inner.insert("requirements_met".into(), Value::Array(reqs_met_json));
    inner.insert("workflow_state".into(), p.workflow_state.clone().into());
    inner.insert("created_at".into(), time(Some(p.created_at)));
    inner.insert("updated_at".into(), time(Some(p.updated_at)));
    inner.insert("collapsed".into(), opt_val(p.collapsed));
    inner.insert("current_position".into(), opt_val(p.current_position));
    inner.insert("completed_at".into(), time(p.completed_at));
    inner.insert("current".into(), opt_val(p.current));
    inner.insert("lock_version".into(), p.lock_version.into());
    inner.insert("evaluated_at".into(), time(p.evaluated_at));
    inner.insert("incomplete_requirements".into(), Value::Array(inc_reqs_json));
    inner.insert("root_account_id".into(), opt_val(p.root_account_id));

    let mut outer = Map::new();
    outer.insert("context_module_progression".into(), Value::Object(inner));
    Ok(Value::Object(outer))
}

pub(super) fn content_tag_as_json(t: &mdb::ContentTagRow, quiz_lti: bool) -> Result<Value, Fallback> {
    let link_settings: Value = match &t.link_settings {
        Some(raw) => serde_json::from_str(raw).unwrap_or(Value::Null),
        None => Value::Null,
    };
    let external_data: Value = match &t.external_data {
        Some(raw) => serde_json::from_str(raw).unwrap_or(Value::Null),
        None => Value::Null,
    };
    let mut inner = Map::new();
    inner.insert("id".into(), t.id.into());
    inner.insert("content_id".into(), opt_val(t.content_id));
    inner.insert("content_type".into(), opt_val(t.content_type.clone()));
    inner.insert("context_id".into(), t.context_id.into());
    inner.insert("context_type".into(), t.context_type.clone().into());
    inner.insert("title".into(), opt_val(t.title.clone()));
    inner.insert("tag".into(), opt_val(t.tag.clone()));
    inner.insert("url".into(), opt_val(t.url.clone()));
    inner.insert("created_at".into(), time(Some(t.created_at)));
    inner.insert("updated_at".into(), time(Some(t.updated_at)));
    inner.insert("comments".into(), opt_val(t.comments.clone()));
    inner.insert("tag_type".into(), opt_val(t.tag_type.clone()));
    inner.insert("context_module_id".into(), opt_val(t.context_module_id));
    inner.insert("position".into(), opt_val(t.position));
    inner.insert("indent".into(), opt_val(t.indent));
    inner.insert("migration_id".into(), Value::Null);
    inner.insert("learning_outcome_id".into(), opt_val(t.learning_outcome_id));
    inner.insert("context_code".into(), opt_val(t.context_code.clone()));
    inner.insert("mastery_score".into(), Value::Null);
    inner.insert("rubric_association_id".into(), Value::Null);
    inner.insert("workflow_state".into(), t.workflow_state.clone().into());
    inner.insert("cloned_item_id".into(), Value::Null);
    inner.insert("associated_asset_id".into(), opt_val(t.associated_asset_id));
    inner.insert(
        "associated_asset_type".into(),
        opt_val(t.associated_asset_type.clone()),
    );
    inner.insert("new_tab".into(), opt_val(t.new_tab));
    inner.insert("link_settings".into(), link_settings);
    inner.insert("root_account_id".into(), t.root_account_id.into());
    inner.insert("external_data".into(), external_data);
    inner.insert("quiz_lti".into(), Value::Bool(quiz_lti));

    let mut outer = Map::new();
    outer.insert("content_tag".into(), Value::Object(inner));
    Ok(Value::Object(outer))
}

pub(super) fn context_module_as_json(cm: &mdb::ContextModuleRow) -> Result<Value, Fallback> {
    let prereqs = mdb::parse_prerequisites(cm.prerequisites.as_deref()).map_err(crate::api::raised::stored_yaml)?;
    let prereqs_json: Vec<Value> = prereqs
        .into_iter()
        .map(|p| {
            let mut m = Map::new();
            m.insert("id".into(), p.id.into());
            m.insert("type".into(), p.kind.into());
            if let Some(n) = p.name {
                m.insert("name".into(), n.into());
            }
            Value::Object(m)
        })
        .collect();
    let reqs = mdb::parse_completion_requirements(cm.completion_requirements.as_deref()).map_err(crate::api::raised::stored_yaml)?;
    let reqs_json: Vec<Value> = reqs
        .into_iter()
        .map(|r| {
            let mut m = Map::new();
            m.insert("id".into(), r.id.into());
            m.insert("type".into(), r.kind.into());
            if let Some(ms) = r.min_score {
                if let Some(n) = serde_json::Number::from_f64(ms) {
                    m.insert("min_score".into(), Value::Number(n));
                }
            }
            if let Some(mp) = r.min_percentage {
                if let Some(n) = serde_json::Number::from_f64(mp) {
                    m.insert("min_percentage".into(), Value::Number(n));
                }
            }
            Value::Object(m)
        })
        .collect();

    let mut inner = Map::new();
    inner.insert("id".into(), cm.id.into());
    inner.insert("context_id".into(), cm.context_id.into());
    inner.insert("context_type".into(), cm.context_type.clone().into());
    inner.insert("name".into(), opt_val(cm.name.clone()));
    inner.insert("position".into(), opt_val(cm.position));
    inner.insert("prerequisites".into(), Value::Array(prereqs_json));
    inner.insert("completion_requirements".into(), Value::Array(reqs_json));
    inner.insert("created_at".into(), time(Some(cm.created_at)));
    inner.insert("updated_at".into(), time(Some(cm.updated_at)));
    inner.insert("workflow_state".into(), cm.workflow_state.clone().into());
    inner.insert("deleted_at".into(), time(cm.deleted_at));
    inner.insert("unlock_at".into(), time(cm.unlock_at));
    inner.insert("migration_id".into(), Value::Null);
    inner.insert(
        "require_sequential_progress".into(),
        opt_val(cm.require_sequential_progress),
    );
    inner.insert("cloned_item_id".into(), Value::Null);
    let comp_events: Vec<Value> = cm
        .completion_events
        .as_deref()
        .map(|s| {
            s.split(',')
                .filter(|x| !x.is_empty())
                .map(|x| Value::String(x.to_string()))
                .collect()
        })
        .unwrap_or_default();
    inner.insert("completion_events".into(), Value::Array(comp_events));
    inner.insert("requirement_count".into(), opt_val(cm.requirement_count));
    inner.insert("root_account_id".into(), opt_val(cm.root_account_id));

    let mut outer = Map::new();
    outer.insert("context_module".into(), Value::Object(inner));
    Ok(Value::Object(outer))
}

fn opt_val<T: Into<Value>>(v: Option<T>) -> Value {
    v.map_or(Value::Null, Into::into)
}
