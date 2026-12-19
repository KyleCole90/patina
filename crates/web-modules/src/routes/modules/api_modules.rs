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
    jwt_encryption_key, modules_visible_to, not_found_msg, parse_id,
    require_user, ruby_array, unauthorized,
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
    api::serve_json(app, req, move |call| {
        super::api_modules_writes::create_action(call, course, lang)
    })
    .await
}

pub(crate) async fn update(
    State(app): State<AppState>,
    Path((course, module_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        super::api_modules_writes::update_action(call, course, module_id, lang)
    })
    .await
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
    let module_id = parse_id(&raw_module)?;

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
            let prereqs = mdb::parse_prerequisites(m.prerequisites.as_deref()).map_err(crate::api::raised::stored_yaml)?;
            if prereqs
                .iter()
                .any(|p| p.kind == "context_module" && p.id == cur)
            {
                to_relock.push(m.id);
            }
        }
    }

    let now = call.ctx.clock.now_naive();
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let shard_opt = canvas_jobs::ruby::shard_id_from_default(default_shard);
    let to_gid = |id: i64| canvas_db::shards::global_id(default_shard, id);

    let mut conn = pool.acquire().await.map_err(Fallback::after_write)?;
    let mut inline_eval_mods: Vec<i64> = Vec::new();
    for &mid in &to_relock {
        let affected = mdb::relock_module_progressions(&mut conn, mid).await?;
        if affected > 0 {
            if call.ctx.app.test_mode {
                inline_eval_mods.push(mid);
            } else {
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
                    .map_err(Fallback::after_write)?;
            }
        }
    }
    drop(conn);
    for mid in inline_eval_mods {
        if let Some(m) = all_mods.iter().find(|m| m.id == mid) {
            for prog in mdb::stale_module_progressions(pool, mid)
                .await
                .map_err(Fallback::after_write)?
            {
                let uid = prog.user_id.ok_or(Fallback::AFTER_WRITE)?;
                if mdb::concluded_enrollment_user(pool, course.id, uid)
                    .await
                    .map_err(Fallback::after_write)?
                {
                    if prog.current != Some(true) {
                        mdb::mark_progression_current(pool, prog.id)
                            .await
                            .map_err(Fallback::after_write)?;
                    }
                    continue;
                }
                super::progression::evaluate_existing(pool, &mut perm, &course, m, prog, now)
                    .await
                    .map_err(Fallback::after_write)?;
            }
        }
    }

    render_single_module_json(&call, &course, cm.id, me, now)
        .await
        .map_err(crate::api::Fallback::after_write)
}

async fn index_action(call: Call, raw_course: String, lang: Option<String>) -> Outcome {
    // `require_user`, skipped by `allow_public_horizon_access` for public horizon courses.
    if call.ctx.login.is_none() {
        // `public_horizon_course?` loads the course first, so its 404 wins
        let public = match find_course(&call, &raw_course).await? {
            Ok(c) => super::public_horizon_course(&call, &c).await?,
            Err(res) => return Ok(res),
        };
        if !public {
            return Ok(call.error(ApiError::Unauthenticated));
        }
    } else if let Some(res) = require_user(&call)? {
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

    // SearchTermHelper.validate_search_term rejects < 2 chars (`SearchTermTooShortError`).
    if let Some(st) = search_term {
        if st.chars().count() < 2 {
            return Ok(call.error(ApiError::Json(
                axum::http::StatusCode::BAD_REQUEST,
                serde_json::json!({
                    "errors": [{
                        "field": "search_term",
                        "code": "invalid",
                        "message": "2 or more characters is required"
                    }]
                }),
            )));
        }
    }

    let mut mods = modules_visible_to(pool, &mut perm, &course, target_user).await?;
    if !inc_items {
        if let Some(st) = search_term {
            mods.retain(|m| m.name.as_deref().is_some_and(|n| matches_search_term(n, st)));
        }
    }

    let page = Page::from_params(&call.params, mods.len())
        .ok_or(Fallback::INVALID_PAGE)?;
    let page_mods = page.slice(&mods);
    let base_url = format!("{}/api/v1/courses/{}/modules", call.origin, canvas_core::id::GlobalId(course.id).to_param());
    let link = page.link_header(&base_url, &call.params);
    crate::after_write::note_link(&link);

    let now = call.ctx.clock.now_naive();
    let page_mod_ids: Vec<i64> = page_mods.iter().map(|m| m.id).collect();

    let mut progs_by_mod: HashMap<i64, mdb::ProgressionRow> = HashMap::new();
    if let Some(sid) = student {
        if !page_mod_ids.is_empty() {
            progs_by_mod =
                super::progression::evaluate_for_modules(pool, &mut perm, &course, page_mods, sid, now)
                    .await?;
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
    let mut mrows = ModuleRows::load(pool, &need, domain_root, now).await?;
    mrows.thumbnail_host = super::default_host(&call.ctx);
    mrows.thumbnail_protocol = crate::routes::context_pages::protocol(call.ctx.app.test_mode);
    super::api_items::load_content_locks(&call, &need, &mut mrows, &mut perm).await?;

    let (mut gscope, cw_scope) = mrows.policy_scopes(target_user, domain_root);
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
        (mrows.assignment_rows.is_some() || !cw_scope.discussion_topics.is_empty()).then_some(&cw_scope),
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
        .project(&call, |p| {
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
                    .map_err(Fallback::from)?;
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
    // `require_user`, skipped by `allow_public_horizon_access` for public horizon courses.
    if call.ctx.login.is_none() {
        // `public_horizon_course?` loads the course first, so its 404 wins
        let public = match find_course(&call, &raw_course).await? {
            Ok(c) => super::public_horizon_course(&call, &c).await?,
            Err(res) => return Ok(res),
        };
        if !public {
            return Ok(call.error(ApiError::Unauthenticated));
        }
    } else if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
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
        super::progression::evaluate_for(pool, &mut perm, &course, cm, sid, now).await?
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
    let mut mrows = ModuleRows::load(pool, &need, domain_root, now).await?;
    mrows.thumbnail_host = super::default_host(&call.ctx);
    mrows.thumbnail_protocol = crate::routes::context_pages::protocol(call.ctx.app.test_mode);
    super::api_items::load_content_locks(&call, &need, &mut mrows, &mut perm).await?;

    let (mut gscope, cw_scope) = mrows.policy_scopes(target_user, domain_root);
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
        (mrows.assignment_rows.is_some() || !cw_scope.discussion_topics.is_empty()).then_some(&cw_scope),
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
        .project(&call, |p| {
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
            .map_err(Fallback::from)?
            .ok_or(Fallback::AFTER_WRITE)
        })
        .await?;

    Ok(call.json(Value::Object(obj?)))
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
    let module_id = parse_id(&raw_module)?;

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

    let now = call.ctx.clock.now_naive();
    let _deleted = destroy_module_db(&call, &course, &cm, me, now).await?;
    render_single_module_json(&call, &course, cm.id, me, now)
        .await
        .map_err(crate::api::Fallback::after_write)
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
    // test mode runs `update_assignment_submissions` inline; it changes
    // something only when the module has overrides
    let recompute = if call.ctx.app.test_mode && mdb::module_has_active_overrides(pool, cm.id).await? {
        super::slm::Recompute::plan(call, course.id, asg_ids.clone()).await?
    } else {
        None
    };

    // `ContentTag.where(context_module_id:).where.not(workflow_state: "deleted").update(...)`
    // saves each tag in the order it loads them.
    let paced_tags = if super::course_has_course_paces_setting(course) {
        canvas_db::module_course_paces::module_live_tag_ids(pool, cm.id).await?
    } else {
        vec![]
    };
    let resets = super::course_paces::deletion_plan(call, course, &paced_tags).await?;
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let shard_opt = canvas_jobs::ruby::shard_id_from_default(default_shard);
    let course_gid = canvas_db::shards::global_id(default_shard, course.id);

    let mut tx = canvas_db::shards::begin_translated(pool, course.id).await.map_err(Fallback::after_write)?;
    // ContextModule#destroy runs the inline callback before saving
    // workflow_state. The deleted module is still a valid prerequisite
    // at this point. A deferred callback sees the committed deletion.
    if call.ctx.app.test_mode {
        update_downstreams(&mut tx, cm, now).await?;
    }
    let deleted = mdb::soft_delete_context_module(&mut tx, cm.id, course.id, now).await?;
    // Each tag's `after_save` publishes its paces before `destroy` enqueues
    // `update_downstreams` and the SLM recompute, so the pace jobs come first.
    tx.commit().await?;
    let saved: Vec<_> = paced_tags
        .iter()
        .map(|&id| super::course_paces::SavedTag { id, deleted: true, position_changed: false })
        .collect();
    super::course_paces::reset_overrides(call, course, resets, now).await?;
    super::course_paces::after_tag_saves(pool, course, &saved, now).await?;
    let mut tx = pool.begin().await.map_err(Fallback::after_write)?;
    if !call.ctx.app.test_mode {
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
            .map_err(Fallback::after_write)?;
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
            .map_err(Fallback::after_write)?;
    }

    tx.commit().await?;
    // `save!`'s `after_save :invalidate_progressions` evaluates them inline
    // outside production
    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = ModPerm::load(call, scope, None, &[cm.id], &[]).await.map_err(Fallback::after_write)?;
    super::api_items_writes::reevaluate_stale_progressions(pool, &mut perm, course, cm.id, now)
        .await
        .map_err(Fallback::after_write)?;
    if let Some(r) = recompute {
        r.run(call, course.id, course.root_account_id).await?;
    }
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
    // `Api.map_non_sis_ids`: keep purely numeric IDs (`ID_REGEX`), drop the rest
    // (`0~5` too); an id past i64 matches no row.
    let mut parsed_ids = Vec::with_capacity(raw_ids.len());
    for raw in &raw_ids {
        let s = raw.trim();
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
        let mut tx = pool.begin().await.map_err(Fallback::after_write)?;
        let mut prog = canvas_jobs::progress::create(
            &mut tx,
            "context_module_batch_update",
            "Course",
            course.id,
            me,
            now,
        )
        .await
        .map_err(crate::api::raised::db_err)?;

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
        .map_err(Fallback::after_write)?;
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

    // write-safety-reset: the background branch above returns

    if event == "delete" {
        for cm in &found_mods {
            destroy_module_db(&call, &course, cm, me, now).await?;
        }
        return Ok(call.json(serde_json::json!({
            "completed": found_ids,
            "progress": Value::Null,
        })));
    }

    apply_publication(&call,&course,&mut perm,&found_mods,event,skip_content_tags).await?;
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
    let module_id = parse_id(&raw_module)?;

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

    // `can_be_duplicated?`: no live tag whose `content_type_class` is "quiz".
    let tags = mdb::context_module_tags_for_modules(pool, &[module_id], true).await?;
    for t in &tags {
        let quiz = match (t.content_type_str(), t.content_id) {
            ("Quizzes::Quiz", _) => true,
            ("Assignment", Some(aid)) => mdb::add_item_asset(pool, course.id, "assignment", aid)
                .await?
                .is_some_and(|a| a.submission_types.as_deref() == Some("online_quiz")),
            _ => false,
        };
        if quiz {
            return Ok(super::bad_request_err(&call, "cannot duplicate this module"));
        }
    }

    duplicate_module_rows(&call, &course, &mut perm, module_id, me, lang.as_deref()).await
}

/// `old_module.duplicate(user:)`, `save!`, `insert_at(old.position + 1)`, for
/// modules whose items are assignments, text headers and URLs.
async fn duplicate_module_rows(
    call: &Call,
    course: &mdb::CourseRow,
    perm: &mut ModPerm<'_>,
    module_id: i64,
    me: Option<i64>,
    lang: Option<&str>,
) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    let viewer = me.ok_or(Fallback::LOGIN_REQUIRED)?;
    let old = mdb::context_modules_by_ids(pool, &[module_id])
        .await?
        .into_iter()
        .next()
        .ok_or(Fallback::NOT_FOUND)?;
    // completion_requirements= validates against the new module's tags
    // before they are attached. None of the old tag ids can match.
    let living: Vec<mdb::ContentTagRow> =
        mdb::module_all_tags_ordered(pool, module_id).await?.into_iter().filter(|t| !t.deleted()).collect();
    let mut sources = Vec::with_capacity(living.len());
    for t in &living {
        match t.content_type_str() {
            "Assignment" | "WikiPage" | "DiscussionTopic" if t.content_id.is_some() => {
                let id = t.content_id.unwrap_or_default();
                sources.push(Some(
                    super::duplicate_content::plan(call, course, perm, t.content_type_str(), id, viewer, lang).await?,
                ));
            }
            _ => sources.push(None),
        }
    }
    let now = call.ctx.clock.now_naive();
    let ct = super::api_items::CopyTitle::new(old.name.as_deref().unwrap_or(""))?;
    // Each copy is saved before the next title is picked. A later
    // failure must never replay an earlier copy on Rails.
    let mut contents = Vec::with_capacity(sources.len());
    for (src, original) in sources.into_iter().zip(&living) {
        contents.push(match src {
            Some(plan) => Some(
                plan.run(call, course, viewer, original.content_type_str() == "Assignment", now)
                    .await
                    .map_err(Fallback::after_write)?,
            ),
            None => None,
        });
    }

    let names = mdb::module_names_starting_with(pool, course.id, &ct.search)
        .await
        .map_err(Fallback::after_write)?;
    let name = ct.pick(&names);
    let max_pos = mdb::not_deleted_module_names_positions(pool, course.id)
        .await
        .map_err(Fallback::after_write)?
        .iter()
        .filter_map(|(_, _, p)| *p)
        .max()
        .unwrap_or(0);
    let events = old.completion_events.as_deref().filter(|e| !e.is_empty());
    let created = mdb::insert_context_module(
        pool,
        course.id,
        course.root_account_id,
        Some(&name),
        max_pos + 1,
        None,
        old.require_sequential_progress,
        Some(&mdb::dump_prerequisites(&[])),
        Some(&mdb::dump_completion_requirements(&[])),
        events,
        old.requirement_count,
        now,
    )
    .await
    .map_err(Fallback::after_write)?;
    let mut locked: Vec<(&'static str, i64)> = Vec::new();
    let mut saved = Vec::with_capacity(living.len());
    for (t, content) in living.iter().zip(&contents) {
        let copy = content.as_ref().map(|d| {
            locked.push((d.table, d.id));
            (d.id, d.title.as_str())
        });
        let id = mdb::duplicate_module_tag(pool, t.id, created.id, copy, now)
            .await.map_err(Fallback::after_write)?;
        saved.push(super::course_paces::SavedTag { id, deleted: false, position_changed: true });
    }
    for (table, id) in &locked {
        mdb::mark_could_be_locked(pool, table, &[*id])
            .await
            .map_err(Fallback::after_write)?;
    }
    // `new_module.save!` saves each copied tag: `update_course_pace_module_items`
    super::course_paces::after_tag_saves(pool, course, &saved, now)
        .await
        .map_err(Fallback::after_write)?;
    super::api_modules_writes::move_module_position(
        pool,
        course.id,
        created.id,
        Some(max_pos + 1),
        old.position.unwrap_or(0) + 1,
        now,
    )
    .await
    .map_err(crate::api::Fallback::after_write)?;

    // Past this point the rows exist: a fallback would make Rails copy again.
    // write-safety: its Err arm answers 500 itself
    match super::web_writes::module_as_json_with_tags(call, course, &created, me, false).await {
        Ok(mut body) => {
            if let Some(obj) = body.as_object_mut() {
                let mut updates = Vec::new();
                for tag in mdb::module_all_tags_ordered(pool, created.id)
                    .await
                    .map_err(Fallback::after_write)?
                {
                    if tag.content_type_str() == "Attachment" {
                        let details =
                            super::add_item::content_details_json(call, course, &created, &tag, viewer, now, true)
                                .await
                                .map_err(Fallback::after_write)?;
                        updates.push(serde_json::json!({
                            "id": tag.id.to_string(),
                            "content_id": tag.content_id,
                            "content_details": details,
                        }));
                    }
                }
                obj.insert("ENV_UPDATE".into(), Value::Array(updates));
            }
            Ok(call.json(body))
        }
        Err(fb) => {
            tracing::error!(reason = fb.0, module = created.id, "module duplicate render failed after write");
            Ok(call.error(ApiError::Status(axum::http::StatusCode::INTERNAL_SERVER_ERROR)))
        }
    }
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
    let mut mrows = ModuleRows::load(pool, &need, domain_root, now).await?;
    mrows.thumbnail_host = super::default_host(&call.ctx);
    mrows.thumbnail_protocol = crate::routes::context_pages::protocol(call.ctx.app.test_mode);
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
            .map_err(Fallback::from)?
            .ok_or(Fallback::AFTER_WRITE)
        })
        .await?;
    Ok(call.json(Value::Object(obj?)))
}

/// Delayed batches can be cancelled between individual module saves.
pub async fn batch_update_one(
    call: &Call,
    course: &mdb::CourseRow,
    cm: &mdb::ContextModuleRow,
    me: Option<i64>,
    event: &str,
    skip_content_tags: bool,
) -> Result<(), Fallback> {
    let now = call.ctx.clock.now_naive();
    if event == "delete" {
        destroy_module_db(call, course, cm, me, now).await?;
        return Ok(());
    }
    if !matches!(event, "publish" | "unpublish") {
        return Ok(());
    }
    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = ModPerm::load(call, scope, None, &[], &[]).await?;
    apply_publication(
        call,
        course,
        &mut perm,
        std::slice::from_ref(cm),
        event,
        skip_content_tags,
    )
    .await
}

async fn apply_publication(
    call: &Call,
    course: &mdb::CourseRow,
    perm: &mut ModPerm<'_>,
    found_mods: &[mdb::ContextModuleRow],
    event: &str,
    skip_content_tags: bool,
) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let target_state = if event == "publish" {
        "active"
    } else {
        "unpublished"
    };
    let want_pub = event == "publish";
    let mut all_tag_ops: Vec<super::api_modules_writes::TagPublishOp> = Vec::new();
    if !skip_content_tags {
        for cm in found_mods {
            let tags = mdb::module_non_deleted_tags(pool, cm.id).await?;
            let ops = super::api_modules_writes::plan_module_tags_publish(
                call, perm, course, &tags, want_pub,
            )
            .await?;
            all_tag_ops.extend(ops);
        }
    }

    let mut tx = pool
        .begin()
        .await
        .map_err(crate::api::Fallback::after_write)?;
    for cm in found_mods {
        if cm.workflow_state != target_state {
            mdb::update_module_workflow_state(&mut tx, cm.id, target_state, now).await?;
        }
    }
    let (saved_tags, effects) =
        super::api_modules_writes::apply_tag_publish_ops(&mut *tx, course, None, all_tag_ops, now)
            .await?;
    mdb::touch_course_conn(&mut tx, course.id, now).await?;
    tx.commit().await?;
    effects.finish(call, course, now).await?;
    if !saved_tags.is_empty() {
        super::course_paces::after_tag_saves(pool, course, &saved_tags, now).await?;
    }

    Ok(())
}


pub async fn update_downstreams(
    tx: &mut canvas_db::PgConnection,
    cm: &mdb::ContextModuleRow,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let all = mdb::course_modules_not_deleted_conn(&mut *tx, cm.context_id).await?;
    let positions: std::collections::HashMap<_, _> = all
        .iter()
        .map(|m| (m.id, m.position.unwrap_or_default()))
        .collect();
    for module in all
        .iter()
        .filter(|m| m.position.unwrap_or_default() > cm.position.unwrap_or_default())
    {
        let mut items = mdb::parse_prerequisites(module.prerequisites.as_deref())
            .map_err(crate::api::raised::stored_yaml)?;
        let len = items.len();
        items.retain(|p| {
            p.kind != "context_module"
                || positions
                    .get(&p.id)
                    .is_some_and(|pos| *pos < module.position.unwrap_or_default())
        });
        if len != items.len() {
            mdb::update_module_prerequisites_yaml(
                &mut *tx,
                module.id,
                &mdb::dump_prerequisites(&items),
                now,
            )
            .await?;
        }
    }
    Ok(())
}
