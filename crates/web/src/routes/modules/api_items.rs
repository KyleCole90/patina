//! `ContextModuleItemsApiController`:
//! - `GET /api/v1/courses/:course_id/module_item_sequence` (`item_sequence`, 778 reqs)
//! - `GET /api/v1/courses/:course_id/modules/:module_id/items` (`index`, 71 reqs)
//! - `GET /api/v1/courses/:course_id/modules/:module_id/items/:id` (`show`, 16 reqs)
//! - `POST /api/v1/courses/:course_id/modules/:module_id/items` (`create`, 33 reqs)
//! - `PUT /api/v1/courses/:course_id/modules/:module_id/items/:id` (`update`, 35 reqs)
//! - `DELETE /api/v1/courses/:course_id/modules/:module_id/items/:id` (`destroy`, 3 reqs)
//! - `GET /api/v1/courses/:course_id/module_item_redirect/:id` (`redirect`, 2 reqs)
//! - `PUT/DELETE .../done`, `POST .../mark_read`, `POST .../select_mastery_path`, `POST .../duplicate`

use std::collections::{HashMap, HashSet};

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_db::modules_rows::{self as mdb, uniq_i64};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};
use canvas_serializers::assignment::AssignmentView;
use canvas_serializers::context_module::{
    ModuleArgs, ModuleItemArgs, ModuleNeed, ModuleRows, ModuleView, api_type_to_canvas_name,
    matches_search_term,
};
use canvas_serializers::View;
use serde_json::{Map, Value, json};

use super::{
    ModPerm, Outcome, accept_language, bad_request_msg, check_english,
    course_conditional_release_enabled, da_filter_user_ids, encryption_key, find_course,
    find_student, is_horizon_course, jwt_encryption_key, module_items_visible_to,
    modules_visible_to, parse_id, redirect_302, require_user, ruby_array,
    unauthorized, unique_i64,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page};

const MAX_SEQUENCES: usize = 10;

pub(crate) async fn item_sequence(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| async move {
        let locale = crate::api::locale::course_locale_for(&call, &course).await?;
        let res = item_sequence_action(call, course, lang).await?;
        crate::api::locale::localized(res, locale.as_deref()).await
    })
    .await
}

pub(crate) async fn index(
    State(app): State<AppState>,
    Path((course, module_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| index_action(call, course, module_id, lang)).await
}

pub(crate) async fn show(
    State(app): State<AppState>,
    Path((course, module_id, id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| show_action(call, course, module_id, id, lang)).await
}

pub(crate) async fn create(
    State(app): State<AppState>,
    Path((course, module_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        super::api_items_writes::create_action(call, course, module_id, lang)
    })
    .await
}

pub(crate) async fn update(
    State(app): State<AppState>,
    Path((course, module_id, id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        super::api_items_writes::update_action(call, course, module_id, id, lang)
    })
    .await
}

pub(crate) async fn destroy(
    State(app): State<AppState>,
    Path((course, module_id, id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| destroy_action(call, course, module_id, id, lang)).await
}

pub(crate) async fn redirect(
    State(app): State<AppState>,
    Path((course, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| redirect_action(call, course, id, lang)).await
}

pub(crate) async fn mark_as_done(
    State(app): State<AppState>,
    Path((course, module_id, id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        progression_item_action(call, course, module_id, id, lang, ProgAction::MarkDone)
    })
    .await
}

pub(crate) async fn mark_as_not_done(
    State(app): State<AppState>,
    Path((course, module_id, id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        progression_item_action(call, course, module_id, id, lang, ProgAction::MarkNotDone)
    })
    .await
}

pub(crate) async fn done_method_override(
    State(app): State<AppState>,
    Path((course, module_id, id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| async move {
        match call.params.get("_method").map(str::to_ascii_lowercase).as_deref() {
            Some("put") => {
                progression_item_action(call, course, module_id, id, lang, ProgAction::MarkDone)
                    .await
            }
            Some("delete") => {
                progression_item_action(call, course, module_id, id, lang, ProgAction::MarkNotDone)
                    .await
            }
            _ => Err(Fallback::method_override_or_no_route(call.params.get("_method"))),
        }
    })
    .await
}

pub(crate) async fn mark_item_read(
    State(app): State<AppState>,
    Path((course, module_id, id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        progression_item_action(call, course, module_id, id, lang, ProgAction::MarkRead)
    })
    .await
}

pub(crate) async fn select_mastery_path(
    State(app): State<AppState>,
    Path((course, module_id, id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        select_mastery_path_action(call, course, module_id, id, lang)
    })
    .await
}

pub(crate) async fn duplicate(
    State(app): State<AppState>,
    Path((course, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| duplicate_action(call, course, id, lang)).await
}

/// `ContextModuleItemsApiController#item_sequence` (778 reqs).
async fn item_sequence_action(call: Call, raw_course: String, lang: Option<String>) -> Outcome {
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    // the sequence JSON has no translated text
    if !crate::api::locale::course_locale_wins(course.locale.as_deref()) {
        check_english(&call, lang.as_deref(), Some(&course)).await?;
    }

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = ModPerm::load(&call, scope, None, &[], &[]).await?;
    let (can_read, read_as_admin) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            (
                p.grants(c, me.map(UserId), "read"),
                p.grants(c, me.map(UserId), "read_as_admin"),
            )
        })
        .await?;
    if !can_read {
        return Ok(unauthorized(&call));
    }

    let Some(raw_type) = call.params.get("asset_type") else {
        return Ok(bad_request_msg(&call, "invalid asset_type"));
    };
    let Some(asset_type) = api_type_to_canvas_name(raw_type) else {
        return Ok(bad_request_msg(&call, "invalid asset_type"));
    };
    let Some(raw_asset_id) = call.params.get("asset_id") else {
        return Ok(bad_request_msg(&call, "missing asset_id"));
    };

    let frame_ext = call.params.boolean("frame_external_urls");
    let v = sequence_items_by_asset_id(&call.ctx, &call.origin, frame_ext, &course, me, read_as_admin, asset_type, raw_asset_id).await?;
    Ok(call.json(v))
}

/// `ApplicationHelper#context_module_sequence_items_by_asset_id` (also `item_sequence`'s body).
#[allow(clippy::too_many_arguments)]
pub(crate) async fn sequence_items_by_asset_id(
    ctx: &crate::ctx::Ctx,
    origin: &str,
    frame_ext: bool,
    course: &mdb::CourseRow,
    me: Option<i64>,
    read_as_admin: bool,
    asset_type: &str,
    raw_asset_id: &str,
) -> Result<Value, Fallback> {
    let pool = ctx.app.db.default_pool();
    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = ModPerm::load_ctx(ctx, scope, None, &[], &[]).await?;
    // Assemble ordered visible tag_ids
    let seq_ids = mdb::sequential_module_item_ids(pool, course.id).await?;
    let vis_tags = module_items_visible_to(pool, &mut perm, course, me).await?;
    let vis_by_id: HashMap<i64, &mdb::ContentTagRow> =
        vis_tags.iter().map(|t| (t.id, t)).collect();
    let tag_ids: Vec<i64> = seq_ids
        .into_iter()
        .filter(|id| vis_by_id.contains_key(id))
        .collect();

    // Find matching indices
    let mut tag_indices: Vec<usize> = Vec::new();
    if asset_type == "ContentTag" {
        let target: i64 = raw_asset_id.parse().unwrap_or(0);
        for (ix, &tid) in tag_ids.iter().enumerate() {
            if tid == target {
                tag_indices.push(ix);
            }
        }
    } else {
        let resolved_id: Option<i64> = if asset_type == "WikiPage" {
            if let Some(wid) = course.wiki_id {
                let perm_links = perm
                    .account_feature_enabled(
                        perm.env.site_admin_id.unwrap_or(course.root_account_id),
                        "permanent_page_links",
                    )
                    .await?;
                if perm_links {
                    match mdb::wiki_page_id_by_lookup_slug(pool, course.id, raw_asset_id).await? {
                        Some(id) => Some(id),
                        None => mdb::wiki_page_id_by_url(pool, wid, raw_asset_id).await?,
                    }
                } else {
                    mdb::wiki_page_id_by_url(pool, wid, raw_asset_id).await?
                }
            } else {
                None
            }
        } else {
            Some(raw_asset_id.parse().unwrap_or(0))
        };

        let mut associated_asg_id: Option<i64> = None;
        if let Some(rid) = resolved_id {
            if asset_type == "Quizzes::Quiz" {
                let qm = mdb::quizzes_meta(pool, &[rid]).await?;
                associated_asg_id = qm.get(&rid).and_then(|q| q.assignment_id);
            } else if asset_type == "DiscussionTopic" {
                let dm = mdb::discussions_meta(pool, &[rid]).await?;
                associated_asg_id = dm.get(&rid).and_then(|d| d.assignment_id);
            }
        }

        let mut matching: HashSet<i64> = HashSet::new();
        for &tid in &tag_ids {
            if let Some(tag) = vis_by_id.get(&tid) {
                if let Some(rid) = resolved_id {
                    if tag.content_type_str() == asset_type && tag.content_id == Some(rid) {
                        matching.insert(tid);
                    }
                }
                if let Some(aid) = associated_asg_id {
                    if tag.content_type_str() == "Assignment" && tag.content_id == Some(aid) {
                        matching.insert(tid);
                    }
                }
            }
        }
        if !matching.is_empty() {
            for (ix, &tid) in tag_ids.iter().enumerate() {
                if matching.contains(&tid) {
                    tag_indices.push(ix);
                }
            }
        }
    }

    tag_indices.sort_unstable();
    if tag_indices.len() > MAX_SEQUENCES {
        tag_indices.truncate(MAX_SEQUENCES);
    }

    if tag_indices.is_empty() {
        return Ok(json!({ "items": [], "modules": [] }));
    }

    let mut needed_tag_ids = Vec::new();
    for &ix in &tag_indices {
        needed_tag_ids.push(tag_ids[ix]);
        if ix > 0 {
            needed_tag_ids.push(tag_ids[ix - 1]);
        }
        if ix + 1 < tag_ids.len() {
            needed_tag_ids.push(tag_ids[ix + 1]);
        }
    }
    let uniq_needed_tags = uniq_i64(needed_tag_ids);
    let needed_mod_ids: Vec<i64> = unique_i64(
        uniq_needed_tags
            .iter()
            .filter_map(|tid| vis_by_id.get(tid).and_then(|t| t.context_module_id)),
    );

    let now = ctx.clock.now_naive();
    let domain_root = ctx.domain_root_account.id;
    let da_users = da_filter_user_ids(pool, &mut perm, course, me, false).await?;
    let need = ModuleNeed {
        course_id: course.id,
        modules: needed_mod_ids.clone(),
        tags: uniq_needed_tags.clone(),
        viewer: me,
        include_content_details: false,
        include_estimated_durations: false,
        load_module_tags: true,
        include_unpublished_tags: true,
        filter_da: da_users.is_some(),
        da_user_ids: da_users.unwrap_or_default(),
    };
    let mut mrows = ModuleRows::load(pool, &need, domain_root, now).await?;
    mrows.thumbnail_host = super::default_host(ctx);

    // Check CYOE / mastery paths only when returning items; Rails leaves
    // `mastery_path` null unless an active rule matches a returned item's assignment.
    let cyoe_enabled = course_conditional_release_enabled(&mut perm, &course).await?;
    let mut mastery: HashMap<i64, Value> = HashMap::new();
    if let (true, Some(uid)) = (cyoe_enabled, me) {
        let rules = mdb::conditional_release_rules_for_course(pool, course.id, None).await?;
        if !rules.is_empty() {
            let mut items = Vec::with_capacity(tag_indices.len());
            for &ix in &tag_indices {
                if let Some(tag) = mrows.tags.get(&tag_ids[ix]) {
                    let asg_id = match (tag.content_type_str(), tag.content_id) {
                        ("Assignment", Some(id)) => Some(id),
                        ("Quizzes::Quiz" | "Quiz", Some(id)) => {
                            mrows.quizzes.get(&id).and_then(|q| q.assignment_id)
                        }
                        ("DiscussionTopic", Some(id)) => {
                            mrows.discussions.get(&id).and_then(|d| d.assignment_id)
                        }
                        ("WikiPage", Some(id)) => {
                            mrows.wiki_pages.get(&id).and_then(|w| w.assignment_id)
                        }
                        _ => None,
                    };
                    items.push((tag.id, asg_id));
                }
            }
            let is_student = perm
                .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], Some(UserId(uid)), "participate_as_student"))
                .await?;
            mastery = super::mastery_paths::sequence_mastery_paths(ctx, origin, course.id, uid, is_student, &items).await?;
        }
    }

    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut ser_perm = ModPerm::load_ctx(ctx, scope, None, &needed_mod_ids, &uniq_needed_tags).await?;
    let origin = origin.to_string();

    let result: Result<Value, Fallback> = ser_perm
        .ask(|p| {
            let mv = ModuleView {
                p,
                rows: &mrows,
                assignment_view: None,
                viewer: me,
                domain_root,
                origin: &origin,
                now,
            };
            let mut items_out = Vec::with_capacity(tag_indices.len());
            for (item_pos, &ix) in tag_indices.iter().enumerate() {
                // Rails overwrites local `opts` inside the CYOE block after item 0,
                // dropping `:can_view_published` for subsequent items and `modules`.
                let item_cvp = if cyoe_enabled && item_pos > 0 {
                    None
                } else {
                    Some(read_as_admin)
                };
                let current = mv
                    .module_item_json(&ModuleItemArgs {
                        tag_id: tag_ids[ix],
                        module_id: None,
                        progression: None,
                        includes: &[],
                        can_view_published: item_cvp,
                        can_have_estimated_time: false,
                        frame_external_urls: frame_ext,
                        only: None,
                        for_admin: false,
                    })
                    .map_err(Fallback::from)?;
                let prev = if ix > 0 {
                    Value::Object(
                        mv.module_item_json(&ModuleItemArgs {
                            tag_id: tag_ids[ix - 1],
                            module_id: None,
                            progression: None,
                            includes: &[],
                            can_view_published: item_cvp,
                            can_have_estimated_time: false,
                            frame_external_urls: frame_ext,
                            only: None,
                            for_admin: false,
                        })
                        .map_err(Fallback::from)?,
                    )
                } else {
                    Value::Null
                };
                let next = if ix + 1 < tag_ids.len() {
                    Value::Object(
                        mv.module_item_json(&ModuleItemArgs {
                            tag_id: tag_ids[ix + 1],
                            module_id: None,
                            progression: None,
                            includes: &[],
                            can_view_published: item_cvp,
                            can_have_estimated_time: false,
                            frame_external_urls: frame_ext,
                            only: None,
                            for_admin: false,
                        })
                        .map_err(Fallback::from)?,
                    )
                } else {
                    Value::Null
                };
                let mut node = Map::new();
                node.insert("current".into(), Value::Object(current));
                node.insert("prev".into(), prev);
                node.insert("next".into(), next);
                if cyoe_enabled {
                    let mp = mastery.get(&tag_ids[ix]).cloned().unwrap_or(Value::Null);
                    node.insert("mastery_path".into(), mp);
                }
                items_out.push(Value::Object(node));
            }
            let mut mods_out = Vec::with_capacity(needed_mod_ids.len());
            for &mid in &needed_mod_ids {
                if let Some(mjson) = mv
                    .module_json(&ModuleArgs {
                        module_id: mid,
                        progression: None,
                        includes: &[],
                        can_view_published: if cyoe_enabled { false } else { read_as_admin },
                        can_have_estimated_time: false,
                        can_have_requirement_count: false,
                        search_term: None,
                        frame_external_urls: frame_ext,
                        only: None,
                    })
                    .map_err(Fallback::from)?
                {
                    mods_out.push(Value::Object(mjson));
                }
            }
            let mut root = Map::new();
            root.insert("items".into(), Value::Array(items_out));
            root.insert("modules".into(), Value::Array(mods_out));
            Ok(Value::Object(root))
        })
        .await?;

    result
}

/// `ContextModuleItemsApiController#index` (71 reqs).
async fn index_action(
    call: Call,
    raw_course: String,
    raw_module: String,
    lang: Option<String>,
) -> Outcome {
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

    let includes = ruby_array(&call.params, "include");
    // `include[]=mastery_paths`: `conditional_release_json` is nil unless conditional release
    // is on and the student has rules (`rules_data` is [] without a student).
    let mastery_null = includes.iter().any(|s| s == "mastery_paths");
    let mastery_student = if mastery_null && course_conditional_release_enabled(&mut perm, &course).await? {
        student
    } else {
        None
    };
    // The serializer leaves `mastery_paths` to this handler.
    let includes: Vec<String> = includes.into_iter().filter(|s| s != "mastery_paths").collect();

    let search_term = call.params.get("search_term").filter(|s| !s.is_empty());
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

    let now = call.ctx.clock.now_naive();
    let prog = if let Some(sid) = student {
        super::progression::evaluate_for(pool, &mut perm, &course, cm, sid, now).await?
    } else {
        None
    };

    let da_users = da_filter_user_ids(pool, &mut perm, &course, target_user, false).await?;
    let is_teacher = perm
        .ask(|p| p.grants(p.context_module(cm.id), target_user.map(UserId), "read_as_admin"))
        .await?;
    let mut tags = mdb::context_module_tags_for_modules(pool, &[cm.id], is_teacher).await?;
    if !is_teacher && target_user.is_some() {
        if let Some(ref dau) = da_users {
            super::progression::filter_tags_for_da(pool, course.id, dau, &mut tags, false).await?;
        }
    }
    if let Some(st) = search_term {
        tags.retain(|t| t.title.as_deref().is_some_and(|ti| matches_search_term(ti, st)));
    }

    let only_params = ruby_array(&call.params, "only");
    let has_only = call.params.has("only");
    let (page_tags, link) = if has_only {
        (tags.as_slice(), String::new())
    } else {
        let page = Page::from_params(&call.params, tags.len())
            .ok_or(Fallback::INVALID_PAGE)?;
        let base_url = format!(
            "{}/api/v1/courses/{raw_course}/modules/{raw_module}/items",
            call.origin
        );
        let l = page.link_header(&base_url, &call.params);
        // Rails sets Link when paginating, before serializing each item.
        crate::after_write::note_link(&l);
        (page.slice(&tags), l)
    };

    let page_tag_ids: Vec<i64> = page_tags.iter().map(|t| t.id).collect();
    let inc_details = includes.iter().any(|s| s == "content_details");
    let inc_durations = includes.iter().any(|s| s == "estimated_durations");
    let domain_root = call.ctx.domain_root_account.id;
    let need = ModuleNeed {
        course_id: course.id,
        modules: vec![cm.id],
        tags: page_tag_ids.clone(),
        viewer: target_user,
        include_content_details: inc_details,
        include_estimated_durations: inc_durations,
        load_module_tags: false,
        include_unpublished_tags: true,
        filter_da: false,
        da_user_ids: vec![],
    };
    let mut mrows = ModuleRows::load(pool, &need, domain_root, now).await?;
    mrows.thumbnail_host = super::default_host(&call.ctx);
    // Contentless tag locks read the progression evaluated above for the student.
    if let (Some(sid), true, Some(_)) = (student, inc_details, prog.as_ref()) {
        if target_user == Some(sid) {
            mrows.viewer_observer =
                Some(canvas_db::enrollments_store::user_has_been_observer(pool, course.id, sid).await?);
        }
    }
    // `ContextModule#available_for?` for this module's tags, from the evaluated progression,
    // so assignment locks in a gated module don't need Rails.
    if let (Some(ar), Some(p)) = (mrows.assignment_rows.as_mut(), prog.as_ref()) {
        let mut locks = HashMap::new();
        for t in ar.module_tags.values().flatten() {
            if t.context_module_id == cm.id {
                let seq_locked = cm.require_sequential_progress == Some(true)
                    && t.position.zip(p.current_position).is_some_and(|(tp, cp)| cp < tp);
                locks.insert(t.id, p.workflow_state == "locked" || seq_locked);
            }
        }
        ar.module_tag_locks = Some(locks);
    }
    let (mut gscope, cw_scope) = match &mrows.assignment_rows {
        Some(ar) => ar.policy_scopes(target_user, domain_root),
        None => (GroupScope::default(), Default::default()),
    };
    if let Some(u) = target_user {
        gscope.users.push(UserId(u));
    }
    gscope.courses.push(CourseId(course.id));
    let mut ser_perm = ModPerm::load(
        &call,
        gscope,
        mrows.assignment_rows.as_ref().map(|_| &cw_scope),
        &[cm.id],
        &page_tag_ids,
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

    // `conditional_release_json` per item, keyed by tag id.
    let mastery: HashMap<i64, Value> = match (mastery_student, target_user) {
        (Some(st), Some(viewer)) if !has_only => {
            let mut items = Vec::with_capacity(page_tags.len());
            for t in page_tags.iter() {
                let aid = match (t.content_type_str(), t.content_id) {
                    ("Assignment", Some(id)) => Some(id),
                    ("Quizzes::Quiz" | "Quiz", Some(id)) => mrows.quizzes.get(&id).and_then(|q| q.assignment_id),
                    ("DiscussionTopic", Some(id)) => mrows.discussions.get(&id).and_then(|d| d.assignment_id),
                    ("WikiPage", Some(id)) => mrows.wiki_pages.get(&id).and_then(|w| w.assignment_id),
                    _ => None,
                };
                items.push((t.id, aid));
            }
            super::mastery_paths::mastery_paths_for_items(&call, course.id, st, viewer, &items).await?
        }
        _ => HashMap::new(),
    };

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
            let mut list = Vec::with_capacity(page_tags.len());
            for t in page_tags {
                let obj = mv
                    .module_item_json(&ModuleItemArgs {
                        tag_id: t.id,
                        module_id: Some(cm.id),
                        progression: prog.as_ref(),
                        includes: &includes,
                        can_view_published: Some(can_view_published),
                        can_have_estimated_time: is_horizon,
                        frame_external_urls: frame_ext,
                        only: has_only.then_some(only_params.as_slice()),
                        for_admin: false,
                    })
                    .map_err(Fallback::from)?;
                let mut obj = obj;
                if mastery_null && !has_only {
                    let mp = mastery.get(&t.id).cloned().unwrap_or(Value::Null);
                    obj.insert("mastery_paths".into(), mp);
                }
                list.push(Value::Object(obj));
            }
            Ok(list)
        })
        .await?;

    Ok(api::with_link(call.json(Value::Array(out?)), &link))
}

/// get_module_item checks visibility for the student being viewed.
/// A visible item's value is whether that user can see unpublished content.
async fn item_visibility(
    pool: &canvas_db::PgPool,
    perm: &mut ModPerm<'_>,
    course: &mdb::CourseRow,
    target_user: Option<i64>,
    tag: &mdb::ContentTagRow,
) -> Result<Option<bool>, Fallback> {
    let can_read_admin = perm
        .ask(|p| {
            p.grants(
                &p.facts.courses[&CourseId(course.id)],
                target_user.map(UserId),
                "read_as_admin",
            )
        })
        .await?;
    if !can_read_admin {
        if !tag.active() {
            return Ok(None);
        }
        // `ContentTag#visible_to_user?`: the item's assignment (or quiz) must be visible;
        // ungraded topics, pages and links always are.
        let graded = match (tag.content_type_str(), tag.content_id) {
            ("Assignment" | "Quizzes::Quiz" | "Quiz", _) => true,
            ("DiscussionTopic", Some(id)) => mdb::discussions_meta(pool, &[id])
                .await?
                .get(&id)
                .is_some_and(|d| d.assignment_id.is_some()),
            ("WikiPage", Some(id)) => mdb::wiki_pages_meta(pool, &[id])
                .await?
                .get(&id)
                .is_some_and(|w| w.assignment_id.is_some()),
            _ => false,
        };
        if graded && mdb::course_has_selective_release_overrides(pool, course.id).await? {
            if let Some(users) = da_filter_user_ids(pool, perm, course, target_user, false).await? {
                let mut one = vec![tag.clone()];
                super::progression::filter_tags_for_da(pool, course.id, &users, &mut one, false).await?;
                if one.is_empty() {
                    return Ok(None);
                }
            }
        }
    }

    Ok(Some(can_read_admin))
}

/// `ContextModuleItemsApiController#show` (16 reqs).
async fn show_action(
    call: Call,
    raw_course: String,
    raw_module: String,
    raw_id: String,
    lang: Option<String>,
) -> Outcome {
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    check_english(&call, lang.as_deref(), Some(&course)).await?;
    let module_id = parse_id(&raw_module)?;
    let tag_id = parse_id(&raw_id)?;

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me
            .into_iter()
            .chain(call.params.get("student_id").and_then(crate::api::find::where_id))
            .map(UserId)
            .collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = ModPerm::load(&call, scope, None, &[module_id], &[tag_id]).await?;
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

    let tags = mdb::content_tags_by_ids(pool, &[tag_id]).await?;
    let Some(tag) = tags
        .into_iter()
        .find(|t| t.context_module_id == Some(cm.id) && !t.deleted())
    else {
        return Ok(call.error(ApiError::NotFound));
    };

    let Some(can_read_admin) = item_visibility(pool, &mut perm, &course, target_user, &tag).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let is_horizon = is_horizon_course(&perm, &course).await?;
    if let (true, Some(uid)) = (is_horizon, me) {
        // `@item.context_module_action(@current_user, :read)`
        let item = super::progression::ItemTag {
            tag_id: tag.id,
            context_module_id: cm.id,
            position: tag.position,
        };
        super::progression::read_action(&call.ctx, course.id, uid, std::slice::from_ref(&item)).await?;
    }

    let now = call.ctx.clock.now_naive();
    let prog = if let Some(sid) = student {
        super::progression::evaluate_for(pool, &mut perm, &course, cm, sid, now).await?
    } else {
        None
    };

    let includes = ruby_array(&call.params, "include");
    let inc_details = includes.iter().any(|s| s == "content_details");
    let inc_durations = includes.iter().any(|s| s == "estimated_durations");
    let domain_root = call.ctx.domain_root_account.id;
    let need = ModuleNeed {
        course_id: course.id,
        modules: vec![cm.id],
        tags: vec![tag.id],
        viewer: target_user,
        include_content_details: inc_details,
        include_estimated_durations: inc_durations,
        load_module_tags: false,
        include_unpublished_tags: true,
        filter_da: false,
        da_user_ids: vec![],
    };
    let mut mrows = ModuleRows::load(pool, &need, domain_root, now).await?;
    mrows.thumbnail_host = super::default_host(&call.ctx);
    // Contentless tag locks read the progression evaluated above for the student.
    if let (Some(sid), true, Some(_)) = (student, inc_details, prog.as_ref()) {
        if target_user == Some(sid) {
            mrows.viewer_observer =
                Some(canvas_db::enrollments_store::user_has_been_observer(pool, course.id, sid).await?);
        }
    }
    let (mut gscope, cw_scope) = match &mrows.assignment_rows {
        Some(ar) => ar.policy_scopes(target_user, domain_root),
        None => (GroupScope::default(), Default::default()),
    };
    if let Some(u) = target_user {
        gscope.users.push(UserId(u));
    }
    gscope.courses.push(CourseId(course.id));
    let mut ser_perm = ModPerm::load(
        &call,
        gscope,
        mrows.assignment_rows.as_ref().map(|_| &cw_scope),
        &[cm.id],
        &[tag.id],
    )
    .await?;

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
            mv.module_item_json(&ModuleItemArgs {
                tag_id: tag.id,
                module_id: Some(cm.id),
                progression: prog.as_ref(),
                includes: &includes,
                can_view_published: Some(can_read_admin),
                can_have_estimated_time: is_horizon,
                frame_external_urls: frame_ext,
                only: None,
                for_admin: false,
            })
            .map_err(Fallback::from)
        })
        .await?;

    Ok(call.json(Value::Object(obj?)))
}

async fn destroy_action(
    call: Call,
    raw_course: String,
    _raw_module: String,
    raw_id: String,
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
    let tag_id = parse_id(&raw_id)?;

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
    let allowed = perm
        .ask(|p| p.grants(p.context_module(cm_id), me.map(UserId), "update"))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let now = call.ctx.clock.now_naive();
    let _deleted = destroy_tag_db(&call, &course, cm_id, &tag, me, now).await?;

    let domain_root = call.ctx.domain_root_account.id;
    let need = ModuleNeed {
        course_id: course.id,
        modules: vec![cm_id],
        tags: vec![tag.id],
        viewer: me,
        include_content_details: false,
        include_estimated_durations: false,
        load_module_tags: false,
        include_unpublished_tags: true,
        filter_da: false,
        da_user_ids: vec![],
    };
    let mut mrows = ModuleRows::load(pool, &need, domain_root, now).await?;
    mrows.thumbnail_host = super::default_host(&call.ctx);
    let ser_scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut ser_perm = ModPerm::load(&call, ser_scope, None, &[cm_id], &[tag.id]).await.map_err(Fallback::after_write)?;
    let origin = call.origin.clone();
    let obj: Result<Map<String, Value>, Fallback> = ser_perm
        .ask(|p| {
            let mv = ModuleView {
                p,
                rows: &mrows,
                assignment_view: None,
                viewer: me,
                domain_root,
                origin: &origin,
                now,
            };
            mv.module_item_json(&ModuleItemArgs {
                tag_id: tag.id,
                module_id: Some(cm_id),
                progression: None,
                includes: &[],
                can_view_published: None,
                can_have_estimated_time: false,
                frame_external_urls: false,
                only: None,
                for_admin: false,
            })
            .map_err(Fallback::from)
        })
        .await
        .map_err(Fallback::after_write)?;
    Ok(call.json(Value::Object(obj.map_err(Fallback::after_write)?)))
}

/// Shared `ContentTag#destroy` side effects: remove completion requirement, soft-delete tag,
/// touch context_module, and enqueue `SubmissionLifecycleManager#recompute` via `canvas_jobs::ruby`.
pub(crate) async fn destroy_tag_db(
    call: &Call,
    course: &mdb::CourseRow,
    cm_id: i64,
    tag: &mdb::ContentTagRow,
    me: Option<i64>,
    now: chrono::NaiveDateTime,
) -> Result<mdb::ContentTagRow, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let slm_info = mdb::tag_assignment_info_for_slm(pool, tag).await?;
    // test mode runs the recompute inline; it changes something only when
    // the tag leaves a module with overrides
    let recompute = match slm_info {
        Some((aid, _, _)) if call.ctx.app.test_mode && mdb::module_has_active_overrides(pool, cm_id).await? => {
            super::slm::Recompute::plan(call, course.id, vec![aid]).await?
        }
        _ => None,
    };

    let mods = mdb::context_modules_by_ids(pool, &[cm_id]).await?;
    let cm = mods.into_iter().next().ok_or(Fallback::NOT_FOUND)?;
    let mut reqs = mdb::parse_completion_requirements(cm.completion_requirements.as_deref()).map_err(crate::api::raised::stored_yaml)?;
    let before = reqs.len();
    reqs.retain(|r| r.id != tag.id);
    let new_reqs_yaml = (reqs.len() != before).then(|| mdb::dump_completion_requirements(&reqs));

    let resets = super::course_paces::deletion_plan(call, course, &[tag.id]).await?;
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let shard_opt = canvas_jobs::ruby::shard_id_from_default(default_shard);
    let course_gid = default_shard * 10_000_000_000_000 + course.id;

    let mut tx = pool.begin().await.map_err(Fallback::after_write)?;
    mdb::update_module_completion_requirements(&mut tx, cm_id, new_reqs_yaml.as_deref(), now)
        .await?;
    let deleted = mdb::soft_delete_content_tag(&mut tx, tag.id, now).await?;
    // `save!` runs the tag's `after_save` (pace publish) before `destroy`
    // enqueues the SLM recompute.
    tx.commit().await?;
    let saved = [super::course_paces::SavedTag { id: tag.id, deleted: true, position_changed: false }];
    super::course_paces::reset_overrides(call, course, resets, now).await?;
    super::course_paces::after_tag_saves(pool, course, &saved, now).await?;
    let mut tx = pool.begin().await.map_err(Fallback::after_write)?;

    if let Some((aid, auditable, has_subs)) = slm_info {
        if !call.ctx.app.test_mode {
            let auditable_ids = if auditable { vec![aid] } else { vec![] };
            let (mut slm_job, mut slm_opts) =
                canvas_jobs::ruby::submission_lifecycle_manager_recompute_course(
                    course.id,
                    course_gid,
                    vec![aid],
                    auditable_ids,
                    true,
                    me,
                    "rust:content_tag#destroy",
                    has_subs,
                    shard_opt,
                );
            let asg_gid = default_shard * 10_000_000_000_000 + aid;
            slm_opts.singleton = Some(format!(
                "cached_due_date:calculator:Assignment:{asg_gid}:UpdateGrades:1"
            ));
            let _ = &mut slm_job;
            canvas_jobs::ruby::enqueue(&mut tx, &slm_job, &slm_opts, now)
                .await
                .map_err(Fallback::after_write)?;
        }
    }

    tx.commit().await?;
    if let Some(r) = recompute {
        r.run(call, course.id, course.root_account_id).await?;
    }
    Ok(deleted)
}

/// `ContextModuleItemsApiController#redirect` (2 reqs).
async fn redirect_action(
    call: Call,
    raw_course: String,
    raw_id: String,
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
    let tag_id = parse_id(&raw_id)?;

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
    let mods = mdb::context_modules_by_ids(pool, &[cm_id]).await?;
    let Some(cm) = mods.into_iter().next() else {
        return Ok(call.error(ApiError::NotFound));
    };

    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = ModPerm::load(&call, scope, None, &[cm.id], &[tag.id]).await?;
    let (can_read, can_update, is_student) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            (
                p.grants(c, me.map(UserId), "read"),
                p.grants(p.context_module(cm.id), me.map(UserId), "update"),
                p.grants(c, me.map(UserId), "participate_as_student"),
            )
        })
        .await?;
    if !can_read {
        return Ok(unauthorized(&call));
    }
    if (tag.unpublished() || cm.unpublished()) && !can_update {
        return Ok(unauthorized(&call));
    }
    if tag.content_type_str() != "ExternalUrl" {
        return Ok(bad_request_msg(&call, "incorrect module item type"));
    }
    // `@tag.context_module_action(@current_user, :read)`; `update_for` skips non-students.
    if let (true, Some(uid)) = (is_student, me) {
        let item = super::progression::ItemTag {
            tag_id: tag.id,
            context_module_id: cm.id,
            position: tag.position,
        };
        super::progression::read_action(&call.ctx, course.id, uid, std::slice::from_ref(&item)).await?;
    }
    let Some(url) = tag.url.as_deref() else {
        return Err(Fallback::raised(
            "ActionController::ActionControllerError",
            "Cannot redirect to nil!".into(),
        ));
    };
    redirect_302(url, false)
}

#[derive(Clone, Copy)]
enum ProgAction {
    MarkDone,
    MarkNotDone,
    MarkRead,
}

async fn progression_item_action(
    call: Call,
    raw_course: String,
    raw_module: String,
    raw_id: String,
    lang: Option<String>,
    action: ProgAction,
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
    let tag_id = parse_id(&raw_id)?;

    let pool = call.ctx.app.db.default_pool();
    let Some(uid) = call.ctx.login.as_ref().map(|l| l.user.id) else {
        return Ok(unauthorized(&call));
    };
    let scope = GroupScope {
        users: vec![UserId(uid)],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = ModPerm::load(&call, scope, None, &[module_id], &[tag_id]).await?;
    let (can_read, is_student, can_read_as_admin, can_view_unpub) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            (
                p.grants(c, Some(UserId(uid)), "read"),
                p.grants(c, Some(UserId(uid)), "participate_as_student"),
                p.grants(c, Some(UserId(uid)), "read_as_admin"),
                p.grants(p.context_module(module_id), Some(UserId(uid)), "view_unpublished_items"),
            )
        })
        .await?;
    if !can_read {
        return Ok(unauthorized(&call));
    }

    let vis_mods = modules_visible_to(pool, &mut perm, &course, Some(uid)).await?;
    let Some(cm) = vis_mods.into_iter().find(|m| m.id == module_id) else {
        return Ok(call.error(ApiError::NotFound));
    };
    let tags = mdb::content_tags_by_ids(pool, &[tag_id]).await?;
    let Some(tag) = tags
        .into_iter()
        .find(|t| t.context_module_id == Some(module_id) && !t.deleted())
    else {
        return Ok(call.error(ApiError::NotFound));
    };
    if (tag.unpublished() || cm.unpublished()) && !can_view_unpub {
        return Ok(call.error(ApiError::NotFound));
    }

    let now = call.ctx.clock.now_naive();
    let reqs = mdb::parse_completion_requirements(cm.completion_requirements.as_deref()).map_err(crate::api::raised::stored_yaml)?;

    match action {
        ProgAction::MarkRead => {
            if !can_read_as_admin {
                // Only reject if locked; for content shared across multiple modules, fall back
                // to Rails' `content.locked_for?` when this module is locked.
                let this_mod_locked = if cm.unpublished() || cm.unlock_at.is_some_and(|u| u > now) {
                    true
                } else if let Some(p) =
                    super::progression::evaluate_for(pool, &mut perm, &course, &cm, uid, now)
                        .await?
                {
                    let seq_locked = cm.require_sequential_progress == Some(true)
                        && p.current_position
                            .is_some_and(|cp| tag.position.is_some_and(|tp| cp < tp));
                    p.workflow_state == "locked" || seq_locked
                } else {
                    false
                };
                if this_mod_locked {
                    let mut still_locked = true;
                    if let (Some(cid), ct) = (tag.content_id, tag.content_type_str()) {
                        if matches!(
                            ct,
                            "Assignment" | "WikiPage" | "DiscussionTopic" | "Quizzes::Quiz" | "Attachment"
                        ) {
                            let all_course_tags =
                                mdb::course_context_module_tags(pool, course.id, true).await?;
                            let other_mod = all_course_tags.iter().any(|ot| {
                                ot.id != tag.id
                                    && ot.content_id == Some(cid)
                                    && ot.content_type_str() == ct
                                    && ot.context_module_id != Some(cm.id)
                            });
                            if other_mod {
                                let lock = super::redirect_lock::content_locked_for(
                                    &mut perm,
                                    &course,
                                    ct,
                                    cid,
                                    uid,
                                )
                                .await?;
                                still_locked = lock.locked;
                            }
                        }
                    }
                    if still_locked {
                        return Ok(super::web_status_json(
                            &call,
                            axum::http::StatusCode::FORBIDDEN,
                            serde_json::json!({ "message": "The module item is locked." }),
                        ));
                    }
                }
            }
            if is_student {
                if let Some(prog) =
                    super::progression::evaluate_for(pool, &mut perm, &course, &cm, uid, now)
                        .await?
                {
                    if prog.workflow_state != "locked" {
                        if reqs.iter().any(|r| r.id == tag.id && r.kind == "must_view") {
                            let mut met =
                                mdb::parse_requirements_met(prog.requirements_met.as_deref())
                                    .unwrap_or_default();
                            if !met.iter().any(|r| r.id == tag.id && r.kind == "must_view") {
                                met.push(mdb::RequirementMet {
                                    id: tag.id,
                                    kind: "must_view".into(),
                                    min_score: None,
                                    min_percentage: None,
                                });
                                let met_yaml = mdb::dump_requirements_met(&met);
                                let inc = mdb::parse_incomplete_requirements(
                                    prog.incomplete_requirements.as_deref(),
                                )
                                .unwrap_or_default();
                                let inc_yaml = mdb::dump_incomplete_requirements(&inc);
                                let updated = mdb::update_progression_requirements_outdated(
                                    pool, prog.id, &met_yaml, &inc_yaml, now,
                                )
                                .await?;
                                super::progression::evaluate_existing(
                                    pool, &mut perm, &course, &cm, updated, now,
                                )
                                .await.map_err(Fallback::after_write)?;
                            }
                        }
                    }
                }
            }
            Ok(call.json(serde_json::json!({ "message": "OK" })))
        }
        ProgAction::MarkDone => {
            if is_student {
                if let Some(prog) =
                    super::progression::evaluate_for(pool, &mut perm, &course, &cm, uid, now)
                        .await.map_err(Fallback::after_write)?
                {
                    if prog.workflow_state != "locked" {
                        if reqs
                            .iter()
                            .any(|r| r.id == tag.id && r.kind == "must_mark_done")
                        {
                            let mut met =
                                mdb::parse_requirements_met(prog.requirements_met.as_deref())
                                    .unwrap_or_default();
                            if !met
                                .iter()
                                .any(|r| r.id == tag.id && r.kind == "must_mark_done")
                            {
                                met.push(mdb::RequirementMet {
                                    id: tag.id,
                                    kind: "must_mark_done".into(),
                                    min_score: None,
                                    min_percentage: None,
                                });
                                let met_yaml = mdb::dump_requirements_met(&met);
                                let inc = mdb::parse_incomplete_requirements(
                                    prog.incomplete_requirements.as_deref(),
                                )
                                .unwrap_or_default();
                                let inc_yaml = mdb::dump_incomplete_requirements(&inc);
                                let updated = mdb::update_progression_requirements_outdated(
                                    pool, prog.id, &met_yaml, &inc_yaml, now,
                                )
                                .await?;
                                super::progression::evaluate_existing(
                                    pool, &mut perm, &course, &cm, updated, now,
                                )
                                .await.map_err(Fallback::after_write)?;
                            }
                            sync_planner_override(pool, &mut perm, &course, uid, &tag, true, now)
                                .await?;
                        }
                    }
                }
            }
            Ok(call.json(serde_json::json!({ "message": "OK" })))
        }
        ProgAction::MarkNotDone => {
            if let Some(prog) = mdb::find_progression(pool, cm.id, uid).await? {
                let mut met = mdb::parse_requirements_met(prog.requirements_met.as_deref())
                    .unwrap_or_default();
                let mut inc =
                    mdb::parse_incomplete_requirements(prog.incomplete_requirements.as_deref())
                        .unwrap_or_default();
                met.retain(|r| r.id != tag.id);
                inc.retain(|r| r.id != tag.id);
                let met_yaml = mdb::dump_requirements_met(&met);
                let inc_yaml = mdb::dump_incomplete_requirements(&inc);
                let updated = mdb::update_progression_requirements_outdated(
                    pool, prog.id, &met_yaml, &inc_yaml, now,
                )
                .await?;
                super::progression::evaluate_existing(
                    pool, &mut perm, &course, &cm, updated, now,
                )
                .await.map_err(Fallback::after_write)?;
                if reqs
                    .iter()
                    .any(|r| r.id == tag.id && r.kind == "must_mark_done")
                {
                    sync_planner_override(pool, &mut perm, &course, uid, &tag, false, now).await?;
                }
            }
            Ok(call.json(serde_json::json!({ "message": "OK" })))
        }
    }
}

async fn sync_planner_override(
    pool: &canvas_db::PgPool,
    perm: &mut ModPerm<'_>,
    course: &mdb::CourseRow,
    uid: i64,
    tag: &mdb::ContentTagRow,
    complete: bool,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    let ct = tag.content_type_str();
    if !matches!(ct, "Assignment" | "WikiPage" | "DiscussionTopic" | "Quizzes::Quiz") {
        return Ok(());
    }
    let Some(cid) = tag.content_id else {
        return Ok(());
    };
    let planner_on = perm
        .account_feature_enabled(course.root_account_id, "student_planner")
        .await?;
    if planner_on {
        mdb::upsert_planner_override_completion(pool, uid, cid, ct, complete, now).await?;
    }
    Ok(())
}

async fn select_mastery_path_action(
    call: Call,
    raw_course: String,
    raw_module: String,
    raw_id: String,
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
    let tag_id = parse_id(&raw_id)?;

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me
            .into_iter()
            .chain(call.params.get("student_id").and_then(crate::api::find::where_id))
            .map(UserId)
            .collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = ModPerm::load(&call, scope, None, &[module_id], &[tag_id]).await?;
    let student = match find_student(&call, &mut perm, &course).await? {
        Ok(s) => s,
        Err(res) => return Ok(res),
    };
    let (can_read, can_edit_asgs) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            (
                p.grants(c, me.map(UserId), "read"),
                p.grants(c, me.map(UserId), "manage_assignments_edit"),
            )
        })
        .await?;
    if !can_read {
        return Ok(unauthorized(&call));
    }
    if student != me && !can_edit_asgs {
        return Ok(unauthorized(&call));
    }
    let cyoe = course_conditional_release_enabled(&mut perm, &course).await?;
    if !cyoe {
        return Ok(bad_request_msg(&call, "mastery paths not enabled"));
    }
    if !call.params.has("assignment_set_id") {
        return Ok(bad_request_msg(&call, "assignment_set_id required"));
    }

    let vis_mods = modules_visible_to(pool, &mut perm, &course, student.or(me)).await?;
    if !vis_mods.iter().any(|m| m.id == module_id) {
        return Ok(call.error(ApiError::NotFound));
    }
    let tags = mdb::content_tags_by_ids(pool, &[tag_id]).await?;
    let Some(tag) = tags
        .into_iter()
        .find(|t| t.context_module_id == Some(module_id) && !t.deleted())
    else {
        return Ok(call.error(ApiError::NotFound));
    };
    if item_visibility(pool, &mut perm, &course, student.or(me), &tag)
        .await?
        .is_none()
    {
        return Ok(call.error(ApiError::NotFound));
    }
    let Some(trigger) = canvas_db::module_course_paces::tag_assignment_id(pool, tag.id).await? else {
        return Ok(bad_request_msg(&call, "requested item is not an assignment"));
    };
    let choice = call
        .params
        .get("assignment_set_id")
        .and_then(crate::api::find::where_id);
    let (Some(student), Some(viewer), Some(choice)) = (student, me, choice) else {
        return Ok(call.error(ApiError::NotFound));
    };
    super::mastery_paths::select(&call, &course, module_id, trigger, student, viewer, choice).await
}

async fn duplicate_action(
    call: Call,
    raw_course: String,
    raw_id: String,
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
    let tag_id = parse_id(&raw_id)?;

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
    let allowed = perm
        .ask(|p| p.grants(p.context_module(cm_id), me.map(UserId), "update"))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    // `duplicate_able?`: only assignments, discussion topics and wiki pages.
    if !matches!(tag.content_type_str(), "Assignment" | "DiscussionTopic" | "WikiPage") {
        return Ok(super::bad_request_msg(&call, "Item cannot be duplicated"));
    }

    let me = me.expect("require_user returned without a login");
    let Some(src_id) = tag.content_id else {
        return if tag.content_type_str() == "Assignment" {
            Ok(super::bad_request_msg(&call, "Item cannot be duplicated"))
        } else {
            Err(Fallback::nil_method("duplicate"))
        };
    };
    if tag.content_type_str() == "Assignment"
        && (!mdb::assignment_can_duplicate(pool, src_id).await?
            || canvas_db::assignments_store::assignment_quiz_tool(pool, src_id).await?.is_some())
    {
        return Ok(super::bad_request_msg(&call, "Item cannot be duplicated"));
    }
    let plan = super::duplicate_content::plan(&call, &course, &mut perm, tag.content_type_str(), src_id, me, lang.as_deref())
        .await?;
    // the new tag's `update_module_item_submissions`
    let recompute = if mdb::module_has_active_overrides(pool, cm_id).await? {
        super::slm::plan_item(&call, course.id, tag.content_type_str(), src_id).await?
    } else {
        None
    };
    let cm = mdb::context_modules_by_ids(pool, &[cm_id])
        .await?
        .into_iter()
        .next()
        .ok_or(Fallback::NOT_FOUND)?;

    let now = call.ctx.clock.now_naive();
    let dup = plan.run(&call, &course, me, false, now).await?;
    let (new_id, title) = (dup.id, dup.title.clone());
    // `context_module.add_item(type:, indent:, id:)`: the copy is unpublished
    let position = mdb::max_tag_position(pool, cm.id).await? + 1;
    let new_tag = mdb::insert_module_tag(
        pool,
        &mdb::NewModuleTag {
            course_id: course.id,
            root_account_id: course.root_account_id,
            module_id: cm.id,
            content_id: Some(new_id),
            content_type: Some(dup.content_type),
            resource_link_id: None,
            title: &title,
            url: None,
            new_tab: None,
            position,
            indent: tag.indent,
            workflow_state: "unpublished",
        },
        now,
    )
    .await?;
    mdb::mark_could_be_locked(pool, dup.table, &[new_id]).await?;
    // `new_tag.insert_at(original_tag.position + 1)`
    let mut conn = pool.acquire().await?;
    mdb::tag_insert_at(&mut conn, cm.id, new_tag, Some(position), tag.position.unwrap_or(0) + 1, now).await?;
    drop(conn);
    // `add_item`'s save, then `insert_at`'s when the position moves:
    // `update_course_pace_module_items`
    let mut saved = vec![super::course_paces::SavedTag { id: new_tag, deleted: false, position_changed: true }];
    if tag.position.unwrap_or(0) + 1 != position {
        saved.push(super::course_paces::SavedTag { id: new_tag, deleted: false, position_changed: true });
    }
    super::course_paces::after_tag_saves(pool, &course, &saved, now).await?;
    mdb::touch_context_modules(pool, &[cm.id], now).await?;
    mdb::touch_course(pool, course.id, now).await?;
    if let Some(r) = recompute {
        let copied = mdb::item_assignment_id(pool, dup.content_type, new_id).await.map_err(Fallback::after_write)?;
        r.retarget(copied.into_iter().collect()).run(&call, course.id, course.root_account_id).await?;
    }

    // Past this point the rows exist: a fallback would make Rails copy again.
    let body = async {
        let mut body =
            super::add_item::added_tag_json(&call, &course, &cm, &mut perm, new_tag, me, now, false).await.map_err(crate::api::Fallback::after_write)?;
        let positions: Vec<Value> = mdb::module_tag_id_positions(pool, cm.id)
            .await?
            .into_iter()
            // `quiz_lti` is false without a selected `content_type`
            .map(|(id, pos)| json!({ "content_tag": { "id": id, "position": pos, "quiz_lti": false } }))
            .collect();
        body.as_object_mut().ok_or(crate::api::Fallback::AFTER_WRITE)?.insert("new_positions".into(), Value::Array(positions));
        Ok::<Value, Fallback>(body)
    }
    .await;
    match body {
        Ok(b) => Ok(call.json(b)),
        Err(fb) => {
            tracing::error!(reason = fb.0, new_tag, "duplicate render failed after write");
            Ok(call.error(ApiError::Status(axum::http::StatusCode::INTERNAL_SERVER_ERROR)))
        }
    }
}

/// `DuplicatingObjects#get_copy_title(entity, "Copy", title)`: [`CopyTitle::new`]
/// gives the `search` prefix for `get_potentially_conflicting_titles`, then
/// [`CopyTitle::pick`] takes the titles found.
pub(super) struct CopyTitle {
    potential: String,
    base: String,
    num: u64,
    pub search: String,
}

fn normalize_title(s: &str) -> String {
    s.replace(' ', "-").to_lowercase()
}

impl CopyTitle {
    pub fn new(entity_title: &str) -> Result<CopyTitle, Fallback> {
        let norm = normalize_title(entity_title);
        let is_multiple_copy = norm.rfind("copy-").is_some_and(|i| norm[i + 5..].bytes().all(|b| b.is_ascii_digit()));
        let (potential, num) = if norm.ends_with("copy") || is_multiple_copy {
            let digits: String =
                norm.chars().rev().take_while(char::is_ascii_digit).collect::<Vec<_>>().into_iter().rev().collect();
            (entity_title.to_string(), digits.parse::<u64>().map_or(2, |n| n + 1))
        } else {
            (format!("{entity_title} Copy"), 2)
        };
        let base = if is_multiple_copy {
            potential.trim_end_matches(|c: char| c.is_ascii_digit()).to_string()
        } else {
            format!("{potential} ")
        };
        // `title_base[0...-1]` drops the last character
        let mut search = base.clone();
        search.pop();
        Ok(CopyTitle { potential, base, num, search })
    }

    pub fn pick(mut self, titles: &[String]) -> String {
        let taken: HashSet<String> = titles.iter().map(|t| normalize_title(t)).collect();
        if !taken.contains(&normalize_title(&self.potential)) {
            return self.potential;
        }
        loop {
            let attempt = format!("{}{}", self.base, self.num);
            self.num += 1;
            if !taken.contains(&normalize_title(&attempt)) {
                return attempt;
            }
        }
    }
}

/// [`CopyTitle`] for an assignment without a wiki page.
pub(super) async fn assignment_copy_title(
    pool: &canvas_db::PgPool,
    course_id: i64,
    entity_title: &str,
) -> Result<String, Fallback> {
    let ct = CopyTitle::new(entity_title)?;
    let titles = mdb::active_assignment_titles_starting_with(pool, course_id, &ct.search).await?;
    Ok(ct.pick(&titles))
}
