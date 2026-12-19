//! The part of `routes::modules::api_items` other areas use; the rest is in
//! rust/crates/web-modules/src/routes/modules/api_items.rs.

use std::collections::{HashMap, HashSet};
use canvas_db::modules_rows::{self as mdb, uniq_i64};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};
use canvas_serializers::context_module::{ModuleArgs, ModuleItemArgs, ModuleNeed, ModuleRows, ModuleView};
use serde_json::{Map, Value, json};

use super::{ModPerm, course_conditional_release_enabled, da_filter_user_ids, module_items_visible_to, unique_i64};
use crate::api::{Call, Fallback};

pub const MAX_SEQUENCES: usize = 10;

/// `ApplicationHelper#context_module_sequence_items_by_asset_id` (also `item_sequence`'s body).
#[allow(clippy::too_many_arguments)]
pub async fn sequence_items_by_asset_id(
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
    mrows.thumbnail_protocol = crate::routes::context_pages::protocol(ctx.app.test_mode);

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

/// Shared `ContentTag#destroy` side effects: remove completion requirement, soft-delete tag,
/// touch context_module, and enqueue `SubmissionLifecycleManager#recompute` via `canvas_jobs::ruby`.
pub async fn destroy_tag_db(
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
    let course_gid = canvas_db::shards::global_id(default_shard, course.id);

    let mut tx = canvas_db::shards::begin_translated(pool, course.id).await.map_err(Fallback::after_write)?;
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
            let asg_gid = canvas_db::shards::global_id(default_shard, aid);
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
