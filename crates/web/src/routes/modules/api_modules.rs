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
    Path((course, module_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        relock_action(call, course, module_id, lang)
    })
    .await
}

async fn relock_action(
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

    // Collect `cm` and all transitive prerequisite-dependent modules in this course.
    let all_mods = mdb::course_modules(pool, course.id, true).await?;
    let mut to_relock = vec![cm.id];
    let mut idx = 0;
    while idx < to_relock.len() {
        let cur = to_relock[idx];
        idx += 1;
        for m in &all_mods {
            if to_relock.contains(&m.id) {
                continue;
            }
            let prereqs = mdb::parse_prerequisites(m.prerequisites.as_deref())
                .map_err(|_| Fallback("relock prerequisites yaml"))?;
            if prereqs
                .iter()
                .any(|p| p.kind == "context_module" && p.id == cur)
            {
                to_relock.push(m.id);
            }
        }
    }

    // In test_mode, `delay_if_production` runs `evaluate_all_progressions` synchronously
    // when any unlocked progression exists; fall back only in that case.
    if call.ctx.app.test_mode && mdb::module_has_unlocked_progressions(pool, &to_relock).await? {
        return Err(Fallback("relock_progressions test_mode sync evaluate"));
    }

    let now = call.ctx.clock.now_naive();
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let shard_opt = canvas_jobs::ruby::shard_id_from_default(default_shard);
    let to_gid = |id: i64| default_shard * 10_000_000_000_000 + id;

    let mut conn = pool.acquire().await.map_err(|_| Fallback("db conn"))?;
    for &mid in &to_relock {
        let affected = mdb::relock_module_progressions(&mut conn, mid).await?;
        if affected > 0 && !call.ctx.app.test_mode {
            let job = canvas_jobs::ruby::RubyJob::PerformableMethod(
                canvas_jobs::ruby::PerformableMethod::on_record(
                    "ContextModule",
                    mid,
                    "evaluate_all_progressions",
                ),
            );
            let opts = canvas_jobs::ruby::RubyOptions {
                strand: canvas_jobs::queue::Strand::N(
                    "evaluate_module_progressions".into(),
                    Some(to_gid(course.id).to_string()),
                ),
                singleton: Some(format!("evaluate_module_progressions:{}", to_gid(mid))),
                shard_id: shard_opt,
                ..canvas_jobs::ruby::RubyOptions::default()
            };
            canvas_jobs::ruby::enqueue(&mut conn, &job, &opts, now)
                .await
                .map_err(|_| Fallback("relock_progressions enqueue"))?;
        }
    }

    render_single_module_json(&call, &course, cm.id, me, now).await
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

    // `log_api_asset_access(["modules", @context], "modules", "other")` on page 1 for token requests
    let page_num: i64 = call
        .params
        .get("page")
        .and_then(|s| s.parse().ok())
        .unwrap_or(1);
    if is_token_request(&call) && page_num <= 1 {
        if let Some(uid) = me {
            let mtype = mdb::user_course_membership_type(pool, course.id, uid).await?;
            let asset_code = format!("modules:course_{}", course.id);
            mdb::log_asset_access(
                pool,
                uid,
                "Course",
                course.id,
                course.root_account_id,
                &asset_code,
                "modules",
                "other",
                Some("modules"),
                mtype.as_deref(),
                call.ctx.clock.now_naive(),
            )
            .await?;
        }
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

    if super::course_has_course_paces_setting(&course) {
        return Err(Fallback("context_module destroy with course_paces"));
    }
    let now = call.ctx.clock.now_naive();
    let _deleted = destroy_module_db(&call, &course, &cm, me, now).await?;
    render_single_module_json(&call, &course, cm.id, me, now).await
}

/// Shared `ContextModule#destroy` side effects: soft-delete module + content_tags,
/// update/enqueue `update_downstreams`, and enqueue `SubmissionLifecycleManager#recompute`.
pub(crate) async fn destroy_module_db(
    call: &Call,
    course: &mdb::CourseRow,
    cm: &mdb::ContextModuleRow,
    me: Option<i64>,
    now: NaiveDateTime,
) -> Result<mdb::ContextModuleRow, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let (asg_ids, auditable_ids, has_subs) = mdb::module_assignment_ids_for_slm(pool, cm.id).await?;
    if call.ctx.app.test_mode
        && !asg_ids.is_empty()
        && mdb::module_has_active_overrides(pool, cm.id).await?
    {
        return Err(Fallback("context_module destroy test_mode SLM with overrides"));
    }

    let default_shard = canvas_db::default_shard_id(pool).await?;
    let shard_opt = canvas_jobs::ruby::shard_id_from_default(default_shard);
    let course_gid = default_shard * 10_000_000_000_000 + course.id;

    let mut tx = pool.begin().await.map_err(|_| Fallback("db tx"))?;
    let deleted = mdb::soft_delete_context_module(&mut tx, cm.id, course.id, now).await?;

    if call.ctx.app.test_mode {
        let downstreams = mdb::downstream_modules(&mut tx, course.id, cm.position.unwrap_or(0)).await?;
        for dm in downstreams {
            let mut prereqs = mdb::parse_prerequisites(dm.prerequisites.as_deref())
                .map_err(|_| Fallback("downstream prerequisites yaml"))?;
            let before_len = prereqs.len();
            prereqs.retain(|p| !(p.kind == "context_module" && p.id == cm.id));
            if prereqs.len() != before_len {
                let dumped = mdb::dump_prerequisites(&prereqs);
                mdb::update_module_prerequisites_yaml(&mut tx, dm.id, &dumped, now).await?;
            }
        }
    } else {
        let job = canvas_jobs::ruby::RubyJob::PerformableMethod(
            canvas_jobs::ruby::PerformableMethod::on_record(
                "ContextModule",
                cm.id,
                "update_downstreams",
            ),
        );
        let opts = canvas_jobs::ruby::RubyOptions {
            priority: canvas_jobs::queue::priority::LOW,
            strand: canvas_jobs::queue::Strand::N("context_module_update_downstreams".into(), None),
            shard_id: shard_opt,
            ..canvas_jobs::ruby::RubyOptions::default()
        };
        canvas_jobs::ruby::enqueue(&mut tx, &job, &opts, now)
            .await
            .map_err(|_| Fallback("context_module destroy update_downstreams enqueue"))?;
    }

    if !asg_ids.is_empty() && !call.ctx.app.test_mode {
        let (slm_job, slm_opts) = canvas_jobs::ruby::submission_lifecycle_manager_recompute_course(
            course.id,
            course_gid,
            asg_ids,
            auditable_ids,
            true,
            me,
            "rust:context_modules#destroy",
            has_subs,
            shard_opt,
        );
        canvas_jobs::ruby::enqueue(&mut tx, &slm_job, &slm_opts, now)
            .await
            .map_err(|_| Fallback("context_module destroy SLM enqueue"))?;
    }

    tx.commit().await?;
    Ok(deleted)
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
    // `Api.map_non_sis_ids`: keep purely numeric IDs, ignore non-numeric strings.
    let mut parsed_ids = Vec::with_capacity(raw_ids.len());
    for raw in &raw_ids {
        let s = raw.trim();
        if s.contains('~') {
            return Err(Fallback("cross-shard module_ids"));
        }
        if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) {
            if let Ok(id) = s.parse::<i64>() {
                parsed_ids.push(id);
            }
        }
    }
    let existing = mdb::context_modules_by_ids(pool, &parsed_ids).await?;
    let found_mods: Vec<mdb::ContextModuleRow> = existing
        .into_iter()
        .filter(|m| m.context_id == course.id && m.context_type == "Course" && !m.deleted())
        .collect();
    if found_mods.is_empty() {
        return Ok(not_found_msg(&call, "no modules found"));
    }
    let found_ids: Vec<i64> = found_mods.iter().map(|m| m.id).collect();
    let skip_content_tags = call.params.boolean("skip_content_tags");
    let now = call.ctx.clock.now_naive();

    if call.params.boolean("async") {
        let default_shard = canvas_db::default_shard_id(pool).await?;
        let shard_opt = canvas_jobs::ruby::shard_id_from_default(default_shard);
        let mut tx = pool.begin().await.map_err(|_| Fallback("db tx"))?;
        let mut prog = canvas_jobs::progress::create(
            &mut tx,
            "context_module_batch_update",
            "Course",
            course.id,
            me,
            now,
        )
        .await
        .map_err(|_| Fallback("batch_update progress create"))?;

        let opts = canvas_jobs::ruby::RubyOptions {
            priority: canvas_jobs::queue::priority::HIGH,
            run_at: Some(now),
            max_attempts: 1,
            shard_id: shard_opt,
            ..canvas_jobs::ruby::RubyOptions::default()
        };
        let enqueued = canvas_jobs::ruby::progress_process_job(
            &mut tx,
            &prog,
            canvas_jobs::ruby::Target::ActiveRecord {
                class: "Course".into(),
                id: course.id,
            },
            "batch_update_context_modules",
            vec![],
            vec![
                ("event".into(), canvas_jobs::ruby::RubyValue::Str(event.into())),
                (
                    "module_ids".into(),
                    canvas_jobs::ruby::RubyValue::Array(
                        found_ids
                            .iter()
                            .map(|&id| canvas_jobs::ruby::RubyValue::Int(id))
                            .collect(),
                    ),
                ),
                (
                    "skip_content_tags".into(),
                    canvas_jobs::ruby::RubyValue::Bool(skip_content_tags),
                ),
            ],
            opts,
            false,
            now,
        )
        .await
        .map_err(|_| Fallback("batch_update progress_process_job"))?;
        prog.delayed_job_id = enqueued.id().map(|id| id.to_string());
        tx.commit().await?;

        let ts = canvas_serializers::time(Some(prog.created_at));
        let prog_json = serde_json::json!({
            "progress": {
                "id": prog.id,
                "context_id": prog.context_id,
                "context_type": prog.context_type,
                "user_id": prog.user_id,
                "tag": prog.tag,
                "completion": prog.completion,
                "delayed_job_id": prog.delayed_job_id,
                "workflow_state": prog.workflow_state,
                "created_at": ts,
                "updated_at": canvas_serializers::time(Some(prog.updated_at)),
                "message": prog.message,
                "cache_key_context": Value::Null,
                "results": Value::Null,
            }
        });
        return Ok(call.json(serde_json::json!({
            "completed": Value::Null,
            "progress": prog_json,
        })));
    }

    if super::course_has_course_paces_setting(&course) {
        return Err(Fallback("batch_update_context_modules with course_paces"));
    }

    if event == "delete" {
        for cm in &found_mods {
            destroy_module_db(&call, &course, cm, me, now).await?;
        }
        return Ok(call.json(serde_json::json!({
            "completed": found_ids,
            "progress": Value::Null,
        })));
    }

    // Sync publish / unpublish: handle when `skip_content_tags` is true or all tags are simple
    // (SubHeader / ExternalUrl with no underlying asset state to sync).
    let target_state = if event == "publish" { "active" } else { "unpublished" };
    let mut tags_to_update: Vec<i64> = Vec::new();
    if !skip_content_tags {
        for cm in &found_mods {
            let tags = mdb::module_non_deleted_tags(pool, cm.id).await?;
            for tag in tags {
                let ct = tag.content_type_str();
                if matches!(ct, "ContextModuleSubHeader" | "ExternalUrl") {
                    if tag.workflow_state != target_state {
                        tags_to_update.push(tag.id);
                    }
                } else {
                    return Err(Fallback("batch_update_context_modules content item sync"));
                }
            }
        }
    }

    let mut tx = pool.begin().await.map_err(|_| Fallback("db tx"))?;
    for cm in &found_mods {
        if cm.workflow_state != target_state {
            mdb::update_module_workflow_state(&mut tx, cm.id, target_state, now).await?;
        }
    }
    for tid in tags_to_update {
        mdb::update_tag_workflow_state(&mut tx, tid, target_state, now).await?;
    }
    mdb::touch_course_conn(&mut tx, course.id, now).await?;
    tx.commit().await?;

    Ok(call.json(serde_json::json!({
        "completed": found_ids,
        "progress": Value::Null,
    })))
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
