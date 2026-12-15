//! `DiscussionTopicsController` API actions (`index`, `create`, `update`,
//! `destroy`, `reorder`) and `DiscussionTopicsApiController` (`show`, `duplicate`).

use std::collections::{BTreeSet, HashMap};

use axum::http::StatusCode;
use canvas_db::discussions_store::{
    self as ddb, PinnedFilter, TopicOrderBy, TopicRow, TopicsIndexQuery,
};
use canvas_policy::coursework_facts::CourseworkScope;
use canvas_policy::files_facts::FilesScope;
use canvas_policy::ids::{CourseId, UserId};
use canvas_serializers::discussion::{
    ContextKind, DiscussionNeed, DiscussionRows, DiscussionView, TopicArgs,
};
use serde_json::{Map, Value, json};

use super::super::courses::{Outcome, unauthorized};
use crate::routes::inbox::serialize::truncate_text;
use super::{
    ContextParam, DiscPerm, ResolvedContext, check_prereqs, context_base_scope, context_can,
    encryption_key, include_list, jwt_encryption_key, not_found_anonymous,
    page_offset, page_with_default_per_page, parse_local_id, resolve_context, view,
};
use crate::api::{self, ApiError, Call, Fallback};

const SKIP_SECTION_PERMS: &[&str] = &[
    "read_as_admin",
    "manage_grades",
    "manage_assignments_add",
    "manage_assignments_edit",
    "manage_assignments_delete",
    "manage_course_content_add",
    "manage_course_content_edit",
    "manage_course_content_delete",
];

fn topic_args_from_params(call: &Call, ctx: ContextKind) -> TopicArgs {
    let inc = include_list(&call.params);
    TopicArgs {
        context: Some(ctx),
        user_can_moderate: None,
        skip_permissions: false,
        include_assignment: true,
        exclude_assignment_description: call.params.boolean("exclude_assignment_descriptions"),
        include_all_dates: inc.iter().any(|s| s == "all_dates"),
        override_dates: true,
        include_overrides: inc.iter().any(|s| s == "overrides"),
        include_sections: inc.iter().any(|s| s == "sections"),
        include_sections_user_count: inc.iter().any(|s| s == "sections_user_count"),
        include_context_code: false,
        include_usage_rights: false,
        exclude_messages: false,
        plain_messages: call.params.boolean("plain_messages"),
        text_only: false,
        include_root_topic_fields: false,
        batch_mode: true,
        no_avatar_fallback: call.params.boolean("no_avatar_fallback"),
        no_verifiers: call.params.boolean("no_verifiers"),
    }
}

/// `DiscussionTopicsController#child_topic`: the filter has already authorized
/// the group. Only the named presentation parameters survive the redirect.
pub(super) async fn child_topic(
    ctx: &crate::ctx::Ctx,
    params: &crate::api::Params,
    origin: &str,
    course_id: i64,
    group_id: i64,
    group_name: &str,
    root: &str,
    api: bool,
) -> Outcome {
    let pool = ctx.app.db.default_pool();
    let root_id = crate::api::find::find_id(root)?.ok_or(Fallback::NOT_FOUND)?;
    let topic = ddb::find_topic(pool, "Course", course_id, root_id, false)
        .await?.ok_or(Fallback::NOT_FOUND)?;
    let mut extra = std::collections::BTreeMap::new();
    // The controller calls Hash#merge for headless settings without
    // retaining the result. Only the later assignments reach the URL.
    for key in ["module_item_id", "embed", "display", "session_timezone", "session_locale"] {
        if let Some(v) = params.get(key).filter(|v| !v.trim().is_empty()) {
            extra.insert(key, v);
        }
    }
    let query = extra.into_iter()
        .map(|(k, v)| format!("{k}={}", crate::api::params::cgi_escape(v)))
        .collect::<Vec<_>>().join("&");
    let suffix = if query.is_empty() { query } else { format!("?{query}") };
    let title = format!("{} - {group_name}", topic.title.as_deref().unwrap_or_default());
    let stream = if topic.group_category_id.is_none() && topic.published()
        && topic.cloned_item_id.is_none()
        && !topic.effective_delayed_post_at().is_some_and(|d| d > ctx.clock.now_naive())
    {
        let group = ddb::groups_by_ids(pool, &[group_id]).await?.pop().ok_or(Fallback::NOT_FOUND)?;
        let group_ctx = ResolvedContext::Group(group);
        let recipients = super::topic_stream::topic_stream_participants(
            pool, &group_ctx, topic.user_id, None, ctx.clock.now_naive(),
        ).await?;
        Some((group_ctx, recipients, crate::time_parse::request_zone(ctx).await?))
    } else {
        None
    };
    let (child, created) = ddb::ensure_child_topic(
        pool, root_id, group_id, &truncate_text(&title, 250), ctx.clock.now_naive(),
    ).await?;
    if let Some((group_ctx, recipients, zone)) = stream.filter(|_| created) {
        super::topic_stream::upsert_topic_stream_item_as(
            pool, &group_ctx, child, &recipients, ctx.clock.now_naive(),
            crate::routes::graphql::StreamTimes::Fresh(&zone), None,
        ).await.map_err(Fallback::after_write)?;
    }
    let location = format!("{origin}/groups/{group_id}/discussion_topics/{child}{suffix}");
    crate::routes::modules::redirect_302(&location, !api).map_err(Fallback::after_write)
}

pub(crate) async fn plan_subtopics(
    pool: &canvas_db::PgPool,
    root_id: i64,
    title: Option<&str>,
    category: Option<i64>,
) -> Result<Vec<(i64, String)>, canvas_db::Error> {
    let groups = ddb::subtopic_titles(pool, root_id, title, category).await?;
    Ok(groups.into_iter().map(|(id, title)| (id, truncate_text(&title, 250))).collect())
}

/// Users whose stream items survive a module lock on the topic.
pub(crate) async fn unlocked_stream_users(
    call: &Call, ctx: &ResolvedContext, topic_id: i64, persist_progressions: bool,
) -> Result<Vec<i64>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let users = ddb::topic_stream_instance_users(pool, topic_id).await?;
    let mut lscope = context_base_scope(ctx, call.ctx.user_id());
    lscope.users.extend(users.iter().map(|&u| UserId(u)));
    let lcw = CourseworkScope { discussion_topics: vec![topic_id], ..CourseworkScope::default() };
    let mut lperm = DiscPerm::load(call, &lscope, &lcw, &FilesScope::default()).await?;
    let locked: Vec<bool> = lperm
        .ask(|p| {
            users
                .iter()
                // without `deep_check_if_needed` a missing or stale progression is a lock,
                // so the outcome is never `NeedsEvaluation`
                .map(|&u| {
                    p.item_locked_by_module(&p.facts.wiki.module_locks, "DiscussionTopic", topic_id, Some(UserId(u)), false)
                        != canvas_policy::module_lock::ModuleLockOutcome::Unlocked
                })
                .collect::<Vec<bool>>()
        })
        .await?;
    if persist_progressions {
        // locked_by_module_item? creates missing progressions even without
        // deep evaluation. An assignment invokes it after saving the topic.
        for (&user, &locked) in users.iter().zip(&locked) {
            if locked {
                crate::routes::modules::progression::item_locked(
                    &call.ctx, &lperm.facts.wiki.module_locks, "DiscussionTopic", topic_id, user, false,
                ).await.map_err(Fallback::after_write)?;
            }
        }
    }
    let keep: Vec<i64> = users.iter().zip(&locked).filter(|(_, l)| !**l).map(|(u, _)| *u).collect();
    Ok(keep)
}

pub(super) struct IndexFilters {
    pub search_pattern: Option<String>,
    pub pinned: PinnedFilter,
    pub order_by: TopicOrderBy,
    pub filter_unread_for: Option<i64>,
    pub locked: Option<bool>,
}

// The HTML scope count and the JSON endpoint use the same relation.
pub(super) fn index_filters(params: &api::Params, me: i64, announcements: bool) -> Result<IndexFilters, Value> {
    let search_pattern = match params.get("search_term") {
        Some(term) if !term.trim().is_empty() => {
            if term.chars().count() < 2 {
                return Err(json!({"errors": [{
                    "field": "search_term", "code": "invalid", "message": "2 or more characters is required"
                }]}));
            }
            let esc = term.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
            Some(format!("%{esc}%"))
        }
        _ => None,
    };
    let has = |state| params.get("scope").is_some_and(|s| s.split(',').any(|v| v.trim() == state));
    if (has("pinned") && has("unpinned")) || (has("locked") && has("unlocked")) {
        return Err(json!({"errors": {"scope": "scope is contradictory"}}));
    }
    let pinned = if has("pinned") {
        PinnedFilter::Pinned
    } else if has("unpinned") {
        PinnedFilter::Unpinned
    } else {
        PinnedFilter::Any
    };
    let order_by = match params.get("order_by") {
        Some("recent_activity") => TopicOrderBy::RecentActivity,
        Some("title") => TopicOrderBy::Title,
        _ if announcements => TopicOrderBy::PostedAt,
        _ => TopicOrderBy::Position,
    };
    Ok(IndexFilters {
        search_pattern, pinned, order_by,
        locked: (has("locked") || has("unlocked")).then(|| has("locked")),
        filter_unread_for: (params.get("filter_by") == Some("unread")).then_some(me),
    })
}

/// `DiscussionTopicsController#index` (JSON API for Course & Group).
pub(crate) async fn index(call: Call, ctx_param: ContextParam, lang: Option<String>) -> Outcome {
    if let Some(res) = check_prereqs(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let ctx = match resolve_context(&call, &ctx_param).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();

    let only_announcements = call.params.get("only_announcements").is_some_and(|v| !v.is_empty())
        && call.params.boolean("only_announcements");

    // Check context read + temp_record read right
    let gscope = context_base_scope(&ctx, Some(me));
    let mut perm = DiscPerm::load(
        &call,
        &gscope,
        &CourseworkScope::default(),
        &FilesScope::default(),
    )
    .await?;

    let (ctx_read, can_read_kind, can_moderate, skip_section, can_manage_or_admin) = perm
        .ask(|p| {
            let u = Some(UserId(me));
            let cr = context_can(p, &ctx, u, "read");
            let read_right = if only_announcements {
                "read_announcements"
            } else {
                "read_forum"
            };
            let rk = context_can(p, &ctx, u, read_right);
            let cm = context_can(p, &ctx, u, "moderate_forum");
            let skip_sec = matches!(ctx, ResolvedContext::Course(_))
                && SKIP_SECTION_PERMS
                    .iter()
                    .any(|r| context_can(p, &ctx, u, r));
            let cma = context_can(p, &ctx, u, "manage") || context_can(p, &ctx, u, "read_as_admin");
            (cr, rk, cm, skip_sec, cma)
        })
        .await?;

    if !ctx_read || !can_read_kind {
        return Ok(unauthorized(&call));
    }

    if let (ResolvedContext::Group(group), Some(root)) = (&ctx, call.params.get("root_discussion_topic_id")) {
        if group.context_type == "Course" {
            return child_topic(
                &call.ctx, &call.params, &call.origin, group.context_id, group.id,
                group.name.as_deref().unwrap_or_default(), root, true,
            ).await;
        }
    }

    let IndexFilters { search_pattern, pinned, order_by, filter_unread_for, locked } =
        match index_filters(&call.params, me, only_announcements) {
            Ok(filters) => filters,
            Err(body) => return Ok(call.enc.render(StatusCode::BAD_REQUEST, body)),
        };

    // Blueprint master/child course restrictions when `moderate_forum`
    let bp_status = if can_moderate {
        if let ResolvedContext::Course(c) = &ctx {
            canvas_db::page_env_store::course_blueprint_status(pool, c.id).await?
        } else {
            canvas_db::page_env_store::BlueprintStatus::None
        }
    } else {
        canvas_db::page_env_store::BlueprintStatus::None
    };

    // ScopedToUser & ScopedToSections
    let mut restrict_to_ids: Option<Vec<i64>> = None;
    let mut group_course_visible_root_ids: Option<Vec<i64>> = None;
    let mut restrict_sections_for_user: Option<i64> = None;

    match &ctx {
        ResolvedContext::Course(c) => {
            let full_obs = !ddb::user_is_observing_full_course(pool, me, &[c.id])
                .await?
                .is_empty();
            if !skip_section && !full_obs {
                restrict_sections_for_user = Some(me);
            }
            if !only_announcements && !can_manage_or_admin && !full_obs {
                // Check if user is a student/observer subject to differentiated visibility
                let obs = ddb::user_observer_associated_ids(pool, me, &[c.id]).await?;
                let mut uids = vec![me];
                for (_, sid) in obs {
                    if !uids.contains(&sid) {
                        uids.push(sid);
                    }
                }
                let ungraded = ddb::ungraded_discussion_topics_visible(pool, &uids, &[c.id]).await?;
                let graded = ddb::graded_discussion_topics_visible(pool, &uids, c.id).await?;
                let mut combined: BTreeSet<i64> = ungraded.into_iter().collect();
                combined.extend(graded);
                // Also include topics authored by the user
                let authored = ddb::authored_topic_ids(pool, "Course", c.id, me).await?;
                combined.extend(authored);
                restrict_to_ids = Some(combined.into_iter().collect());
            }
        }
        ResolvedContext::Group(g) => {
            if !only_announcements && g.context_type == "Course" {
                let cid = g.context_id;
                let course_admin = perm
                    .ask(|p| {
                        let c = &p.facts.courses[&CourseId(cid)];
                        p.grants(c, Some(UserId(me)), "manage")
                            || p.grants(c, Some(UserId(me)), "read_as_admin")
                    })
                    .await?;
                let full_obs = !ddb::user_is_observing_full_course(pool, me, &[cid])
                    .await?
                    .is_empty();
                if !course_admin && !full_obs {
                    let obs = ddb::user_observer_associated_ids(pool, me, &[cid]).await?;
                    let mut uids = vec![me];
                    for (_, sid) in obs {
                        if !uids.contains(&sid) {
                            uids.push(sid);
                        }
                    }
                    let ungraded =
                        ddb::ungraded_discussion_topics_visible(pool, &uids, &[cid]).await?;
                    let graded = ddb::graded_discussion_topics_visible(pool, &uids, cid).await?;
                    let mut combined: BTreeSet<i64> = ungraded.into_iter().collect();
                    combined.extend(graded);
                    group_course_visible_root_ids = Some(combined.into_iter().collect());
                }
            }
        }
    }

    let restrict_announcement_dates_now =
        if only_announcements && !can_manage_or_admin {
            Some(now)
        } else {
            None
        };

    // Per-page defaults to 100 in `DiscussionTopicsController#index`!
    // `Folio::InvalidPage` for a page below 1 is the API's 404
    let Some(pre_page) = page_with_default_per_page(&call.params, usize::MAX / 4, 100) else {
        return Ok(call.error(ApiError::Status(axum::http::StatusCode::NOT_FOUND)));
    };

    let (rows_page, total) = ddb::list_context_topics(
        pool,
        &TopicsIndexQuery {
            context_type: ctx.context_type(),
            context_id: ctx.id(),
            only_announcements,
            order_by,
            pinned,
            filter_unread_for,
            restrict_announcement_dates_now,
            restrict_to_ids: restrict_to_ids.as_deref(),
            restrict_sections_for_user,
            group_course_visible_root_ids: group_course_visible_root_ids.as_deref(),
            search_pattern: search_pattern.as_deref(),
            limit: pre_page.per_page,
            offset: page_offset(&pre_page),
        },
    )
    .await?;

    let page = api::Page { total: total as i64, ..pre_page };

    let exclude_cm_locked = call.params.boolean("exclude_context_module_locked_topics");
    let topic_ids: Vec<i64> = rows_page.iter().map(|t| t.id).collect();
    let mut out = Vec::with_capacity(topic_ids.len());

    if !topic_ids.is_empty() {
        let mut targs = topic_args_from_params(&call, ctx.kind());
        targs.user_can_moderate = Some(can_moderate);
        targs.include_root_topic_fields = true;

        let mut drows = DiscussionRows::load(
            pool,
            &DiscussionNeed {
                course: match ctx.kind() {
                    ContextKind::Course(id) => Some(id),
                    _ => None,
                },
                group: match ctx.kind() {
                    ContextKind::Group(id) => Some(id),
                    _ => None,
                },
                topics: topic_ids.clone(),
                viewer: Some(me),
                include_assignment: true,
                include_sections: targs.include_sections,
                include_sections_user_count: targs.include_sections_user_count,
                include_root_topic_fields: true,
                batch_mode: true,
                include_context_enrollment_feed_code: true,
                ..DiscussionNeed::default()
            },
            call.ctx.domain_root_account.id,
            now,
        )
        .await?;
        crate::user_content::prerender_discussions(&call, &mut drows, Some(me)).await;

        let (gs, cw, fs) = drows.policy_scopes(Some(me), call.ctx.domain_root_account.id);
        let mut dperm = DiscPerm::load(&call, &gs, &cw, &fs).await?;
        let enc_key = encryption_key(&call)?;
        let jwt_key = jwt_encryption_key()?;

        let mut mc_data_by_topic: HashMap<i64, Map<String, Value>> = HashMap::new();
        match bp_status {
            canvas_db::page_env_store::BlueprintStatus::Master => {
                if let ResolvedContext::Course(c) = &ctx {
                    if let Some(tpl) = ddb::find_full_master_template(pool, c.id).await? {
                        let tags: HashMap<i64, Option<String>> =
                            ddb::master_content_tag_restrictions_by_content(
                                pool,
                                tpl.id,
                                "DiscussionTopic",
                                &topic_ids,
                            )
                            .await?
                            .into_iter()
                            .collect();
                        for &tid in &topic_ids {
                            let raw = tags.get(&tid).and_then(|o| o.as_deref());
                            let restrictions = super::edit_page::parse_mc_restrictions(raw);
                            let is_restricted =
                                restrictions.values().any(|v| v.as_bool() == Some(true));
                            let mut m = Map::new();
                            m.insert("is_master_course_master_content".into(), json!(true));
                            m.insert("restricted_by_master_course".into(), json!(is_restricted));
                            if is_restricted {
                                m.insert(
                                    "master_course_restrictions".into(),
                                    Value::Object(restrictions),
                                );
                            }
                            mc_data_by_topic.insert(tid, m);
                        }
                    }
                }
            }
            canvas_db::page_env_store::BlueprintStatus::Child => {
                let mig_ids: HashMap<i64, String> = ddb::topic_migration_ids(pool, &topic_ids)
                    .await?
                    .into_iter()
                    .filter_map(|(tid, m)| m.filter(|s| s.starts_with("mc_")).map(|s| (tid, s)))
                    .collect();
                let mids: Vec<String> = mig_ids.values().cloned().collect();
                let tags: HashMap<String, Option<String>> =
                    ddb::child_content_restrictions_by_migration_ids(pool, &mids)
                        .await?
                        .into_iter()
                        .collect();
                for (tid, mid) in mig_ids {
                    let raw = tags.get(&mid).and_then(|o| o.as_deref());
                    let restrictions = super::edit_page::parse_mc_restrictions(raw);
                    let all_locked =
                        restrictions.get("all").and_then(Value::as_bool) == Some(true);
                    let is_restricted = all_locked
                        || ["content", "settings", "state", "availability_dates"]
                            .iter()
                            .any(|k| restrictions.get(*k).and_then(Value::as_bool) == Some(true));
                    let mut m = Map::new();
                    m.insert("is_master_course_child_content".into(), json!(true));
                    m.insert("restricted_by_master_course".into(), json!(is_restricted));
                    if is_restricted {
                        m.insert(
                            "master_course_restrictions".into(),
                            Value::Object(restrictions),
                        );
                    }
                    mc_data_by_topic.insert(tid, m);
                }
            }
            canvas_db::page_env_store::BlueprintStatus::None => {}
        }

        // `reject_context_module_locked_topics` locks with `deep_check_if_needed`: where the
        // facts can't decide, the user's progressions are evaluated first
        let mut deep_locked: HashMap<i64, bool> = HashMap::new();
        if exclude_cm_locked {
            use canvas_policy::module_lock::ModuleLockOutcome;
            let needs: Vec<i64> = dperm
                .ask(|p| {
                    topic_ids
                        .iter()
                        .copied()
                        .filter(|tid| {
                            drows.topics.get(tid).is_some_and(|t| t.context_type == "Course")
                                && drows.topics_with_module_tags.contains(tid)
                                && p.item_locked_by_module(&p.facts.wiki.module_locks, "DiscussionTopic", *tid, Some(UserId(me)), true)
                                    == ModuleLockOutcome::NeedsEvaluation
                        })
                        .collect()
                })
                .await?;
            for tid in needs {
                let lf = &dperm.facts.wiki.module_locks;
                let locked = crate::routes::modules::progression::item_locked_deep(&call.ctx, lf, "DiscussionTopic", tid, me).await?;
                deep_locked.insert(tid, locked.is_some());
            }
        }
        out = dperm
            .ask(|p| -> Result<Vec<Value>, Fallback> {
                let v = view(&call, p, &drows.base);
                let dv = DiscussionView {
                    view: &v,
                    rows: &drows,
                    encryption_key: enc_key,
                    jwt_key,
                };
                let mut res = Vec::with_capacity(topic_ids.len());
                for &tid in &topic_ids {
                    if exclude_cm_locked {
                        if let Some(t) = drows.topics.get(&tid) {
                            if t.context_type == "Course"
                                && drows.topics_with_module_tags.contains(&tid)
                            {
                                match p.item_locked_by_module(
                                    &p.facts.wiki.module_locks,
                                    "DiscussionTopic",
                                    tid,
                                    Some(UserId(me)),
                                    true,
                                ) {
                                    canvas_policy::module_lock::ModuleLockOutcome::Unlocked => {}
                                    canvas_policy::module_lock::ModuleLockOutcome::Locked(_) => {
                                        continue;
                                    }
                                    canvas_policy::module_lock::ModuleLockOutcome::NeedsEvaluation => {
                                        if deep_locked.get(&tid) == Some(&true) {
                                            continue;
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if locked.is_some() {
                        let is_locked = dv.topic_lock_info(tid, false)?.is_some();
                        if locked == Some(false) && is_locked {
                            continue;
                        }
                        if locked == Some(true) && !is_locked {
                            continue;
                        }
                    }
                    let dt = &p.facts.coursework.discussion_topics[&tid];
                    if !p.grants(dt, Some(UserId(me)), "read") {
                        continue;
                    }
                    let mut obj = dv.discussion_topic_api_json(tid, &targs)?;
                    if let Some(mc) = mc_data_by_topic.get(&tid) {
                        for (k, val) in mc {
                            obj.insert(k.clone(), val.clone());
                        }
                    }
                    res.push(Value::Object(obj));
                }
                Ok(res)
            })
            .await??;
    }

    let url = format!("{}{}/discussion_topics", call.origin, ctx.api_prefix());
    let link = page.link_header(&url, &call.params);
    let root = match &ctx {
        ResolvedContext::Course(c) => c.root_account_id,
        ResolvedContext::Group(g) => g.root_account_id,
    };
    call.log_index_access("topics", ctx.context_type(), ctx.id(), root).await?;
    Ok(api::with_link(call.json(Value::Array(out)), &link))
}

/// `DiscussionTopicsApiController#show` (`GET /api/v1/{courses,groups}/:id/discussion_topics/:topic_id`).
pub(crate) async fn show(
    call: Call,
    ctx_param: ContextParam,
    topic_raw: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = check_prereqs(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let ctx = match resolve_context(&call, &ctx_param).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let topic_id = parse_local_id(&topic_raw)?;
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();

    // require_context_and_read_access
    let base_scope = context_base_scope(&ctx, Some(me));
    let mut bperm = DiscPerm::load(
        &call,
        &base_scope,
        &CourseworkScope::default(),
        &FilesScope::default(),
    )
    .await?;
    let ctx_read = bperm
        .ask(|p| context_can(p, &ctx, Some(UserId(me)), "read"))
        .await?;
    if !ctx_read {
        return Ok(unauthorized(&call));
    }

    let Some(topic) = ddb::find_topic(pool, ctx.context_type(), ctx.id(), topic_id, true).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let targs = topic_args_from_params(&call, ctx.kind());
    let mut drows = DiscussionRows::load(
        pool,
        &DiscussionNeed {
            course: match ctx.kind() {
                ContextKind::Course(id) => Some(id),
                _ => None,
            },
            group: match ctx.kind() {
                ContextKind::Group(id) => Some(id),
                _ => None,
            },
            topics: vec![topic.id],
            viewer: Some(me),
            include_assignment: true,
            include_sections: targs.include_sections,
            include_sections_user_count: targs.include_sections_user_count,
            batch_mode: true,
            include_context_enrollment_feed_code: true,
            ..DiscussionNeed::default()
        },
        call.ctx.domain_root_account.id,
        now,
    )
    .await?;
    crate::user_content::prerender_discussions(&call, &mut drows, Some(me)).await;

    let (gs, cw, fs) = drows.policy_scopes(Some(me), call.ctx.domain_root_account.id);
    let mut perm = DiscPerm::load(&call, &gs, &cw, &fs).await?;
    // `require_topic` then `check_differentiated_assignments`: read alone lets
    // the author through, visible_to_user? does not.
    let can_read = perm
        .ask(|p| {
            let dt = &p.facts.coursework.discussion_topics[&topic.id];
            p.grants(dt, Some(UserId(me)), "read") && p.topic_visible_to_user(dt, Some(UserId(me)))
        })
        .await?;
    if !can_read {
        return Ok(unauthorized(&call));
    }
    if topic.anonymous() {
        return Ok(not_found_anonymous(&call));
    }

    let enc_key = encryption_key(&call)?;
    let jwt_key = jwt_encryption_key()?;
    let json_val = perm
        .ask(|p| -> Result<Value, Fallback> {
            let v = view(&call, p, &drows.base);
            let dv = DiscussionView {
                view: &v,
                rows: &drows,
                encryption_key: enc_key,
                jwt_key,
            };
            let obj = dv.discussion_topic_api_json(topic.id, &targs)?;
            Ok(Value::Object(obj))
        })
        .await??;

    super::log_topic_view(pool, &ctx, me, topic.id, topic.title.as_deref(), now).await?;
    Ok(call.json(json_val))
}

/// `DiscussionTopicsController#create` (`POST /api/v1/{courses,groups}/:id/discussion_topics`).
pub(crate) async fn create(
    call: Call,
    ctx_param: ContextParam,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = check_prereqs(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let ctx = match resolve_context(&call, &ctx_param).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();

    let gscope = context_base_scope(&ctx, Some(me));
    let mut perm = DiscPerm::load(
        &call,
        &gscope,
        &CourseworkScope::default(),
        &FilesScope::default(),
    )
    .await?;
    let (ctx_read, can_moderate, can_create_forum, can_read_as_admin, can_manage_content, can_create_ann, can_manage) =
        perm.ask(|p| {
            let u = Some(UserId(me));
            let cr = context_can(p, &ctx, u, "read");
            let cm = context_can(p, &ctx, u, "moderate_forum");
            let cf = context_can(p, &ctx, u, "create_forum");
            let rad = context_can(p, &ctx, u, "read_as_admin");
            let cmc = context_can(p, &ctx, u, "manage_course_content_add");
            let ca = match &ctx {
                ResolvedContext::Course(_) => {
                    context_can(p, &ctx, u, "read_announcements") && cm
                }
                ResolvedContext::Group(_) => cf,
            };
            let mg = context_can(p, &ctx, u, "manage");
            (cr, cm, cf, rad, cmc, ca, mg)
        })
        .await?;
    if !ctx_read {
        return Ok(unauthorized(&call));
    }

    // Quota checks read attachment.size before the topic is built.
    // process_discussion_topic rolls back the entire save on a bad file.
    let invalid_upload = match call.params.value("attachment") {
        None | Some(api::Param::Null | api::Param::Bool(false)) => None,
        Some(v @ (api::Param::Hash(_) | api::Param::Bool(true))) => return Err(Fallback::no_method_on("size", v)),
        Some(v) if v.blank() => None,
        Some(v) => Some(v),
    };
    // `authorized_action(@context.assignments.temp_record, :create)` for any `assignment` param
    if call.params.has("assignment")
        && !perm.ask(|p| context_can(p, &ctx, Some(UserId(me)), "manage_assignments_add")).await?
    {
        return Ok(unauthorized(&call));
    }
    // `apply_assignment_parameters` after the save; `set_assignment: false` is a no-op
    let mut assignment = match call.params.value("assignment") {
        None | Some(api::Param::Null) => None,
        Some(api::Param::Hash(ap)) => Some(ap.clone()),
        Some(v) => return Err(Fallback::no_method_on("key?", v)),
    };
    // process_group_parameters consumes the nested value before the assignment save.
    let nested_group = assignment.as_mut().and_then(|ap| ap.shift_remove("group_category_id"));
    let group_category_raw = call.params.get("group_category_id").or_else(|| nested_group.as_ref()?.text());
    let prefer_date = |key: &str| assignment.as_ref().is_some_and(|ap| ap.contains_key(key));
    let create_assignment = assignment.as_ref().filter(|ap| assignment_requested(ap));

    let is_announcement = call.params.boolean("is_announcement") && can_create_ann;
    // Check DiscussionTopic#user_can_create
    let course_settings = match &ctx {
        ResolvedContext::Course(c) => {
            let cenv = canvas_db::page_env_store::course_env(pool, c.id)
                .await?
                .ok_or(Fallback::NOT_FOUND)?;
            let cs = canvas_policy::facts::Settings::parse(cenv.settings.as_deref());
            Some(cs)
        }
        ResolvedContext::Group(_) => None,
    };
    let allow_student_topics = course_settings
        .as_ref()
        .map_or(true, |cs| cs.not_false("allow_student_discussion_topics"));
    let can_create = (can_create_forum || can_moderate) && (can_read_as_admin || allow_student_topics);
    // An announcement is authorized by its own policy (`can_create_ann`)
    if !can_create && !is_announcement {
        return Ok(unauthorized(&call));
    }

    // Check root account default_discussion_options flag & react_discussions_post flag
    let site_admin = crate::site_admin::id(&call.ctx).await?;
    let fenv = canvas_flags::Env {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: call.ctx.app.test_mode,
    };
    let root_target = canvas_flags::Target::existing(
        &fenv,
        canvas_db::feature_flags::ContextRef::Account(call.ctx.domain_root_account.id),
    )
    .await?;
    let default_disc_opts = fenv.feature_enabled(&root_target, "default_discussion_options").await?;
    let (can_edit_anon, can_edit_opts, can_edit_views) = if default_disc_opts && matches!(ctx, ResolvedContext::Course(_)) {
        perm.ask(|p| {
            let u = Some(UserId(me));
            (
                context_can(p, &ctx, u, "edit_discussion_anonymity"),
                context_can(p, &ctx, u, "edit_discussion_options"),
                context_can(p, &ctx, u, "edit_discussion_views"),
            )
        })
        .await?
    } else {
        (true, true, true)
    };
    let ctx_ref = match &ctx {
        ResolvedContext::Course(c) => canvas_db::feature_flags::ContextRef::Course(c.id),
        ResolvedContext::Group(g) if g.context_type == "Course" => {
            canvas_db::feature_flags::ContextRef::Course(g.context_id)
        }
        ResolvedContext::Group(g) => canvas_db::feature_flags::ContextRef::Account(g.account_id),
    };
    let ctx_target = canvas_flags::Target::existing(&fenv, ctx_ref).await?;
    let react_disc = fenv.feature_enabled(&ctx_target, "react_discussions_post").await?;

    let is_group = matches!(ctx, ResolvedContext::Group(_));

    let raw_title = call.params.get("title").unwrap_or("");
    let title_too_long = raw_title.chars().count() > 255;
    let title = if raw_title.trim().is_empty() {
        "No Title"
    } else {
        raw_title
    };

    let (message, message_too_long): (Option<String>, bool) = match call.params.get("message") {
        Some(m) => {
            let (clean, too_long) = sanitize_topic_message_html(&call, m, TOPIC_MESSAGE_MAX_CHARS).await?;
            (Some(clean), too_long)
        }
        None => (None, false),
    };

    // An announcement's `locked` comes from `lock_comment`, then `locked`, else false;
    // a locked one ignores `discussion_type` and `require_initial_post`
    let announcement_locked = is_announcement
        && if call.params.get("lock_comment").is_some_and(|s| !s.trim().is_empty()) {
            call.params.boolean("lock_comment")
        } else {
            call.params.get("locked").is_some_and(|s| !s.trim().is_empty()) && call.params.boolean("locked")
        };
    let mut invalid_discussion_type = false;
    let discussion_type = match call
        .params
        .get("discussion_type")
        .filter(|s| can_edit_opts && !s.is_empty() && !announcement_locked)
    {
        Some(dt @ ("side_comment" | "threaded" | "not_threaded")) => dt,
        Some(_) => {
            invalid_discussion_type = true;
            "not_threaded"
        }
        None => {
            if react_disc {
                "threaded"
            } else {
                "not_threaded"
            }
        }
    };

    let mut errors = Map::new();
    let anonymous_state: Option<String> = {
        let raw = if !react_disc || !can_edit_anon {
            None
        } else {
            call.params
                .get("anonymous_state")
                .filter(|s| matches!(*s, "full_anonymity" | "partial_anonymity"))
                .map(str::to_string)
        };
        if raw.is_some() {
            if is_group || group_category_raw.is_some() {
                errors.insert(
                    "anonymous_state".into(),
                    json!("Group discussions cannot be anonymous."),
                );
            }
            // `["false", false, "0"].include?(params.dig(:assignment, :set_assignment)) == false`
            if let Some(crate::api::Param::Hash(ap)) = call.params.value("assignment") {
                let ungraded = matches!(
                    ap.get("set_assignment"),
                    Some(crate::api::Param::Bool(false))
                ) || matches!(ap.get("set_assignment"), Some(crate::api::Param::Str(s)) if s == "false" || s == "0");
                if !ungraded {
                    errors.insert("anonymous_state".into(), json!("Anonymous discussions cannot be graded"));
                }
            }
            if !is_group
                && !course_settings
                    .as_ref()
                    .is_some_and(|cs| cs.truthy("allow_student_anonymous_discussion_topics"))
                && !can_manage
            {
                errors.insert(
                    "anonymous_state".into(),
                    json!("You are not able to create an anonymous discussion"),
                );
            }
        }
        raw
    };

    let (is_section_specific, section_ids) =
        parse_and_validate_specific_sections(&call, pool, &ctx, me, &mut errors).await?;

    let group_category_id = match (group_category_raw, &ctx) {
        (None, _) => None,
        // API_ALLOWED_TOPIC_FIELDS_FOR_GROUP excludes group_category_id.
        (Some(_), ResolvedContext::Group(_)) => None,
        (Some(raw), ResolvedContext::Course(c)) => {
            let can_set = perm
                .ask(|p| context_can(p, &ctx, Some(UserId(me)), "manage_groups_add"))
                .await?;
            if !can_set {
                errors.insert("group".into(), json!("You cannot set a grouped discussion as a student."));
                None
            } else if is_announcement {
                errors.insert("group".into(), json!("You cannot use grouped discussion on an announcement."));
                None
            } else {
                let id = crate::api::find::find_id(raw)?.ok_or(Fallback::NOT_FOUND)?;
                match ddb::course_group_category(pool, c.id, id).await? {
                    Some(id) => Some(id),
                    None => return Ok(call.error(ApiError::NotFound)),
                }
            }
        }
    };
    let sort_order = if !can_edit_views {
        "desc"
    } else {
        match call.params.get("sort_order") {
            None => "desc",
            Some(so @ ("asc" | "desc")) => so,
            Some(_) => {
                errors.insert("sort_order".into(), json!("Sort order type not valid"));
                "desc"
            }
        }
    };
    let sort_order_locked = can_edit_views && call.params.boolean("sort_order_locked");
    let expanded = can_edit_opts && call.params.boolean("expanded");
    let expanded_locked = can_edit_opts && call.params.boolean("expanded_locked");

    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let delayed_post_at = if !is_group && call.params.has("delayed_post_at") && !prefer_date("unlock_at") {
        parse_optional_dt(&zone, call.params.get("delayed_post_at"), now)
    } else {
        None
    };
    let lock_at = if !is_group && call.params.has("lock_at") && !prefer_date("lock_at") {
        parse_optional_dt(&zone, call.params.get("lock_at"), now)
    } else {
        None
    };
    let todo_date = if call.params.get("todo_date").is_some_and(|s| !s.is_empty()) {
        if !can_manage_content {
            errors.insert(
                "todo_date".into(),
                json!("You do not have permission to add this topic to the student to-do list."),
            );
            None
        } else {
            parse_optional_dt(&zone, call.params.get("todo_date"), now)
        }
    } else {
        None
    };

    let podcast_has_student_posts =
        can_edit_opts && !is_group && can_moderate && call.params.boolean("podcast_has_student_posts");
    let podcast_enabled =
        can_edit_opts && can_moderate && (podcast_has_student_posts || call.params.boolean("podcast_enabled"));
    let require_initial_post = can_edit_opts && !is_group && !announcement_locked && call.params.boolean("require_initial_post");
    let allow_rating = can_edit_opts && call.params.boolean("allow_rating");
    let only_graders_can_rate = can_edit_opts && call.params.boolean("only_graders_can_rate");
    let sort_by_rating = call.params.boolean("sort_by_rating");

    // workflow_state & locked matching process_future_date_parameters + process_lock_parameters + process_published_parameters
    let should_not_post_yet = delayed_post_at.is_some_and(|d| d > now);
    let should_lock_yet = lock_at.is_some_and(|d| d < now);
    let mut workflow_state = if delayed_post_at.is_some() || lock_at.is_some() {
        if should_not_post_yet {
            "post_delayed"
        } else {
            "active"
        }
    } else {
        "active"
    };
    let mut locked = if delayed_post_at.is_some() || lock_at.is_some() {
        should_lock_yet
    } else {
        false
    };
    if lock_at.is_none() && (is_announcement || call.params.has("locked")) {
        let sl = if is_announcement { announcement_locked } else { call.params.boolean("locked") };
        if sl != locked {
            locked = sl;
        }
    }
    let cur_published = workflow_state != "unpublished";
    if call.params.has("published") {
        let should_pub = call.params.boolean("published");
        if should_pub != cur_published {
            if should_pub {
                workflow_state = if should_not_post_yet {
                    "post_delayed"
                } else {
                    "active"
                };
            } else if can_moderate {
                workflow_state = "unpublished";
            } else {
                errors.insert(
                    "published".into(),
                    json!("You do not have permission to set this topic to draft state."),
                );
            }
        }
    } else if can_moderate && !is_announcement {
        workflow_state = "unpublished";
    }

    if !errors.is_empty() {
        return Ok(call
            .enc
            .render(StatusCode::BAD_REQUEST, json!({ "errors": errors })));
    }

    // ActiveRecord model validations (run on `@topic.update` after `@errors` check)
    let mut model_errors = Map::new();
    if invalid_discussion_type {
        model_errors.insert(
            "discussion_type".into(),
            json!([{ "attribute": "discussion_type", "message": "is not included in the list", "type": "inclusion" }]),
        );
    }
    if message_too_long {
        model_errors.insert("message".into(), message_too_long_error(TOPIC_MESSAGE_MAX_CHARS));
    }
    if title_too_long {
        model_errors.insert(
            "title".into(),
            json!([{ "attribute": "title", "message": "is too long (maximum is 255 characters)", "type": "too_long" }]),
        );
    }
    // A new published topic with assignment parameters is unpublished
    // first. Announcements validate that transition before the first save.
    let assignment_supplied = matches!(call.params.value("assignment"), Some(api::Param::Hash(_)));
    if is_announcement && (workflow_state == "unpublished" || assignment_supplied) {
        // `Announcement#validate_draft_state_change`, reported under `published`
        let m = "This topic cannot be set to draft state because it is an announcement.";
        model_errors.insert(
            "published".into(),
            json!([{ "attribute": "workflow_state", "message": m, "type": m }]),
        );
    }
    if is_announcement && message.as_deref().is_none_or(|m| m.trim().is_empty()) {
        model_errors.insert(
            "message".into(),
            json!([{ "attribute": "message", "type": "blank", "message": "can't be blank" }]),
        );
    }
    if expanded_locked && !expanded {
        model_errors.insert(
            "expanded_locked".into(),
            json!([{
                "attribute": "expanded_locked",
                "message": "Cannot lock a collapsed discussion",
                "type": "Cannot lock a collapsed discussion"
            }]),
        );
    }
    validate_topic_context(
        &call, &ctx, is_announcement, is_section_specific.then_some(section_ids.as_slice()),
        group_category_id.is_some(), &mut model_errors,
    ).await?;
    if !model_errors.is_empty() {
        return Ok(call
            .enc
            .render(StatusCode::BAD_REQUEST, json!({ "errors": model_errors })));
    }
    if is_section_specific && create_assignment.is_some() {
        // apply_assignment_parameters rolls the creation back when the
        // submittable cannot be linked to the assignment.
        let message = "Discussion assignments cannot be section-specific";
        return Ok(call.enc.render(StatusCode::UNPROCESSABLE_ENTITY, json!({
            "errors": [{"field": "is_section_specific", "message": message, "error_code": message}],
        })));
    }

    if is_announcement {
        if let ResolvedContext::Course(c) = &ctx {
            // `respect_context_lock_rules`, and `create_observer_alerts_job`
            if !locked && course_locks_all_announcements(pool, c.id).await? {
                locked = true;
            }
        }
    }

    // `has_a_broadcast_policy` (`Announcement`'s replaces `DiscussionTopic`'s): a new
    // active topic broadcasts when its context is available
    let mut broadcast = if workflow_state == "active" && super::topic_stream::topic_notifications_exist(pool).await? {
        match &ctx {
            ResolvedContext::Course(c) if !canvas_db::notify_store::course_available(pool, c.id).await? => None,
            ResolvedContext::Course(c) if is_announcement => crate::notifications::plan_announcement_sections(
                pool,
                &crate::notifications::AnnouncementFacts {
                    course_id: c.id,
                    root_account_id: c.root_account_id,
                    author: Some(me),
                    locked,
                    section_specific: is_section_specific,
                    message: message.as_deref(),
                    admins_only: should_lock_yet,
                },
                is_section_specific.then_some(section_ids.as_slice()),
            )
            .await?
            .map(TopicCreateBroadcast::Announcement),
            ResolvedContext::Course(c) => {
                let scope = crate::notifications::TopicScope {
                    sections: is_section_specific.then_some(section_ids.as_slice()),
                    admins_only: should_lock_yet,
                };
                let visible = if create_assignment.is_some() {
                    Some(canvas_db::notify_store::course_participants_by_date(pool, c.id).await?)
                } else {
                    None
                };
                crate::notifications::plan_visible_topic(pool, c.id, c.root_account_id, Some(me), message.as_deref(), scope, visible.as_deref())
                    .await?
                    .map(TopicCreateBroadcast::Topic)
            }
            // a course group's topic: `send_notification_for_context?` asks the course
            ResolvedContext::Group(g) if is_announcement && g.context_type == "Course" => {
                group_announcement(pool, g.id, g.context_id, g.root_account_id, Some(me), locked, message.as_deref()).await?
            }
            ResolvedContext::Group(g) if g.context_type == "Course" => {
                if canvas_db::notify_store::course_available(pool, g.context_id).await? {
                    crate::notifications::plan_new_group_topic(pool, g.id, g.context_id, g.root_account_id, Some(me), message.as_deref())
                        .await?
                        .map(TopicCreateBroadcast::Topic)
                } else {
                    None
                }
            }
            ResolvedContext::Group(_) => None,
        }
    } else {
        None
    };
    let stream_recips = if workflow_state == "active" {
        let sids = is_section_specific.then_some(&section_ids[..]);
        match &ctx {
            ResolvedContext::Course(c) if should_lock_yet => {
                Some(canvas_db::assignments_submittable::course_participating_admin_ids(pool, c.id).await?)
            }
            _ => Some(super::topic_stream::topic_active_participants(pool, &ctx, me, sids, now).await?),
        }
    } else {
        None
    };

    // Announcement#create_participants_for_course uses Course#participants
    // (admins followed by students) even when the stream is admins-only.
    let announcement_participants = if is_announcement && stream_recips.is_some() {
        announcement_participant_ids(pool, &ctx, is_section_specific.then_some(section_ids.as_slice()), now).await?
    } else {
        vec![]
    };

    // Pre-resolve outgoing `api_user_content` BEFORE writing to DB so a fallback
    // never double-creates the topic on Rails.
    resolve_disc_api_user_content(&call, &ctx, me, message.as_deref(), "discussion_topic_0").await?;

    let after_position = position_after(&call, pool, &ctx, can_moderate).await?;
    let pinned = call.params.boolean("pinned");
    // `acts_as_list`: announcements list by type, other topics only when pinned
    let position = if is_announcement {
        Some(ddb::max_announcement_position(pool, ctx.context_type(), ctx.id()).await? + 1)
    } else if pinned {
        Some(ddb::max_pinned_topic_position(pool, ctx.context_type(), ctx.id()).await? + 1)
    } else {
        None
    };

    let ctx_root_account_id = match &ctx {
        ResolvedContext::Course(c) => c.root_account_id,
        ResolvedContext::Group(g) => g.root_account_id,
    };
    let ucreq = crate::user_content::Req::from(&call);
    let associations = crate::user_content::plan_associations(
        &ucreq,
        message.as_deref(),
        &crate::user_content::Owner {
            class: "DiscussionTopic",
            id: None,
            context: Some((ctx.context_type(), ctx.id())),
            root_account_id: Some(ctx_root_account_id),
            concern: None,
        },
        Some(me),
    )
    .await?;
    if let Some(upload) = invalid_upload {
        return Err(Fallback::no_method_on("rewind", upload));
    }
    // `is_new && @topic.published? && params[:assignment]`: the topic is saved
    // unpublished, then `publish!`ed after `apply_assignment_parameters`
    let publish_later = assignment_supplied && workflow_state == "active";
    let new_assignment = match create_assignment {
        Some(ap) => {
            let asg_id = run_graded_topic_create(&call, ctx.id(), None, ap, title, !publish_later && workflow_state != "unpublished", message.as_deref(), now).await?;
            if publish_later {
                if let Err(why) = run_graded_topic_publish(&call, ctx.id(), asg_id, title, message.as_deref()).await {
                    ddb::undo_topic_assignment_create(pool, 0, asg_id).await?;
                    return Err(Fallback::after_write(why));
                }
            }
            Some(asg_id)
        }
        _ => None,
    };
    let new_id = ddb::insert_discussion_topic(
        pool,
        &ddb::CreateTopicInput {
            context_type: ctx.context_type(),
            context_id: ctx.id(),
            root_account_id: ctx_root_account_id,
            user_id: me,
            title,
            message: message.as_deref(),
            workflow_state,
            discussion_type,
            delayed_post_at,
            lock_at: fancy_midnight_lock_at(&call, &ctx, lock_at).await?,
            todo_date,
            podcast_enabled,
            podcast_has_student_posts,
            require_initial_post,
            pinned,
            position,
            locked,
            allow_rating,
            only_graders_can_rate,
            sort_by_rating,
            sort_order,
            sort_order_locked,
            expanded,
            expanded_locked,
            anonymous_state: anonymous_state.as_deref(),
            is_section_specific,
            section_ids: &section_ids,
            group_category_id,
            is_announcement,
            // `create_participants_for_course` runs when `should_send_to_stream`
            announcement_participant_ids: &announcement_participants,
            now,
        },
    )
    .await?;
    if let Some(asg_id) = new_assignment {
        ddb::link_topic_assignment(pool, new_id, asg_id, now).await?;
    }
    if publish_later {
        ddb::stamp_topic_publish_later(pool, new_id, now).await?;
    }
    associations.apply(&ucreq, new_id).await?;
    // `after_save :update_subtopics`
    if group_category_id.is_some() {
        let plan = plan_subtopics(pool, new_id, None, None).await?;
        let children = ddb::refresh_subtopics(pool, new_id, &plan, now)
            .await
            .map_err(Fallback::after_write)?;
        // The child saves happen before the parent broadcasts.
        if workflow_state == "active" && super::topic_stream::topic_notifications_exist(pool).await? {
            for ((group, child_title), child) in plan.iter().zip(children) {
                let notification = crate::notifications::plan_new_group_topic(
                    pool, *group, ctx.id(), ctx_root_account_id, Some(me), message.as_deref(),
                ).await.map_err(Fallback::after_write)?;
                if let Some(b) = notification {
                    TopicCreateBroadcast::Topic(b).send(&call, child, child_title, message.as_deref(), now)
                        .await.map_err(Fallback::after_write)?;
                }
            }
            if let Some(TopicCreateBroadcast::Topic(parent)) = &mut broadcast {
                parent.refresh_policies(pool).await.map_err(Fallback::after_write)?;
            }
        }
        // `create_participant` held the author's subscription (`:not_in_group_set`)
        ddb::set_author_participant_subscribed(pool, new_id, me, false).await?;
    }
    // `create_participant` holds a non-member author's subscription (`:not_in_group`)
    if let ResolvedContext::Group(g) = &ctx {
        if !canvas_db::graphql_w12_inbox::has_group_membership(pool, g.id, me)
            .await
            .map_err(crate::api::Fallback::after_write)?
        {
            ddb::set_author_participant_subscribed(pool, new_id, me, false)
                .await
                .map_err(crate::api::Fallback::after_write)?;
        }
    }

    if can_moderate {
        apply_positioning_params(&call, pool, &ctx, after_position, new_id, now)
            .await
            .map_err(crate::api::Fallback::after_write)?;
    }

    if is_announcement && workflow_state == "active" {
        observer_alerts(pool, &ctx, new_id, now).await.map_err(Fallback::after_write)?;
    }
    if let Some(run_at) = delayed_post_at {
        enqueue_delayed_post_job(pool, new_id, is_announcement, run_at, now).await?;
    }
    if let Some(recips) = &stream_recips {
        let zone = crate::time_parse::request_zone(&call.ctx).await?;
        let times = if publish_later {
            // publish! saves the topic again, so the timestamps no longer alias.
            crate::routes::graphql::StreamTimes::Loaded
        } else {
            crate::routes::graphql::StreamTimes::Fresh(&zone)
        };
        super::topic_stream::upsert_topic_stream_item_as(pool, &ctx, new_id, recips, now, times, None)
            .await
            .map_err(crate::api::Fallback::after_write)?;
    }

    if let Some(b) = broadcast {
        b.send(&call, new_id, title, message.as_deref(), now).await.map_err(Fallback::after_write)?;
        // A graded create publishes the saved draft, then the controller
        // reloads the topic and broadcasts against the original version.
        if publish_later && new_assignment.is_some() && !is_announcement {
            if let ResolvedContext::Course(c) = &ctx {
                let topic = canvas_db::graphql_discussions::find_topic(pool, new_id).await?
                    .ok_or(Fallback::AFTER_WRITE)?;
                let visible = super::topic_stream::participants_with_visibility(pool, &ctx, &topic, now)
                    .await.map_err(Fallback::after_write)?;
                let scope = crate::notifications::TopicScope {
                    sections: is_section_specific.then_some(section_ids.as_slice()),
                    admins_only: should_lock_yet,
                };
                if let Some(parent) = crate::notifications::plan_visible_topic(
                    pool, c.id, c.root_account_id, Some(me), message.as_deref(), scope, Some(&visible),
                ).await.map_err(Fallback::after_write)? {
                    TopicCreateBroadcast::Topic(parent).send(&call, new_id, title, message.as_deref(), now)
                        .await.map_err(Fallback::after_write)?;
                }
            }
        }
    }
    // `process_discussion_topic` logs the save as participation
    super::log_topic_participate(pool, &ctx, me, new_id, Some(title), now).await.map_err(Fallback::after_write)?;
    let rewritten_message = resolve_disc_api_user_content(&call, &ctx, me, message.as_deref(), &format!("discussion_topic_{new_id}")).await.map_err(Fallback::after_write)?;
    render_saved_topic(&call, &ctx, new_id, me, now, Some(rewritten_message)).await.map_err(Fallback::after_write)
}

async fn announcement_participant_ids(
    pool: &canvas_db::PgPool,
    ctx: &ResolvedContext,
    sections: Option<&[i64]>,
    now: chrono::NaiveDateTime,
) -> Result<Vec<i64>, Fallback> {
    let ResolvedContext::Course(course) = ctx else { return Ok(Vec::new()) };
    let admins = canvas_db::assignments_submittable::course_participating_admin_ids(pool, course.id).await?;
    let mut ids = super::topic_stream::topic_stream_participants(pool, ctx, None, sections, now).await?;
    ids.sort_by_key(|uid| !admins.contains(uid));
    Ok(ids)
}

/// Announcement#create_observer_alerts_job runs only on activation.
async fn observer_alerts(
    pool: &canvas_db::PgPool,
    ctx: &ResolvedContext,
    topic_id: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    let ResolvedContext::Course(c) = ctx else { return Ok(()) };
    enqueue_observer_alerts(pool, c.id, topic_id, now).await
}

/// [`observer_alerts`] for a course announcement.
pub(crate) async fn enqueue_observer_alerts(
    pool: &canvas_db::PgPool,
    course_id: i64,
    topic_id: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    use canvas_jobs::ruby::{PerformableMethod, RubyJob, RubyOptions, RubyValue, Sender};
    if !ddb::course_has_linked_observers(pool, course_id).await? {
        return Ok(());
    }
    let job = RubyJob::PerformableMethod(
        PerformableMethod::on_record("Announcement", topic_id, "create_observer_alerts")
            .kwargs(vec![("synchronous".into(), RubyValue::Bool(true))])
            .sender(Sender::SelfObject),
    );
    let opts = RubyOptions {
        shard_id: canvas_jobs::ruby::shard_id_from_default(canvas_db::default_shard_id(pool).await?),
        priority: canvas_jobs::queue::priority::LOW,
        max_attempts: 1,
        ..RubyOptions::default()
    };
    let mut conn = pool.acquire().await?;
    canvas_jobs::ruby::enqueue(&mut conn, &job, &opts, now).await.map_err(Fallback::after_write)?;
    Ok(())
}

async fn group_announcement(
    pool: &canvas_db::PgPool, group_id: i64, course_id: i64, root_account_id: i64,
    author: Option<i64>, locked: bool, message: Option<&str>,
) -> Result<Option<TopicCreateBroadcast>, Fallback> {
    let facts = crate::notifications::AnnouncementFacts {
        course_id, root_account_id, author, locked, message, section_specific: false, admins_only: false,
    };
    Ok(crate::notifications::plan_context_announcement(pool, &facts, None, Some(group_id))
        .await?.map(TopicCreateBroadcast::Announcement))
}

/// The broadcast a new topic sends once it is written.
enum TopicCreateBroadcast {
    Announcement(crate::notifications::AnnouncementBroadcast),
    Topic(crate::notifications::TopicBroadcast),
}

impl TopicCreateBroadcast {
    async fn send(
        self,
        call: &Call,
        id: i64,
        title: &str,
        message: Option<&str>,
        now: chrono::NaiveDateTime,
    ) -> Result<(), Fallback> {
        let pool = call.ctx.app.db.default_pool();
        let base = crate::notifications::base_url(&call.ctx);
        match self {
            Self::Announcement(b) => b.send(pool, &base, id, title, message, now).await?,
            Self::Topic(b) => b.send(pool, &base, id, title, message, now).await?,
        }
        Ok(())
    }
}

/// `DiscussionTopicsController#update` (`PUT /api/v1/{courses,groups}/:id/discussion_topics/:topic_id`).
pub(crate) async fn update(
    call: Call,
    ctx_param: ContextParam,
    topic_raw: String,
    lang: Option<String>,
    raw: Option<crate::routes::raw_request::RawRequest>,
) -> Outcome {
    if let Some(res) = super::check_prereqs(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let ctx = match resolve_context(&call, &ctx_param).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let topic_id = parse_local_id(&topic_raw)?;
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let Some(topic) = ddb::find_topic(pool, ctx.context_type(), ctx.id(), topic_id, true).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let gscope = context_base_scope(&ctx, Some(me));
    let cw = CourseworkScope {
        discussion_topics: std::iter::once(topic.id).chain(topic.root_topic_id).collect(),
        assignments: topic.assignment_id.into_iter().collect(),
        ..CourseworkScope::default()
    };
    let mut perm = DiscPerm::load(&call, &gscope, &cw, &FilesScope::default()).await?;
    let (ctx_read, can_update, can_moderate, can_manage_content, can_update_root) = perm
        .ask(|p| {
            let u = Some(UserId(me));
            let cr = context_can(p, &ctx, u, "read");
            let dt = &p.facts.coursework.discussion_topics[&topic.id];
            let root_update = topic
                .root_topic_id
                .and_then(|r| p.facts.coursework.discussion_topics.get(&r))
                .is_some_and(|rt| p.grants(rt, u, "update"));
            (
                cr,
                p.grants(dt, u, "update"),
                context_can(p, &ctx, u, "moderate_forum"),
                context_can(p, &ctx, u, "manage_course_content_add"),
                root_update,
            )
        })
        .await?;
    if !ctx_read {
        return Ok(unauthorized(&call));
    }
    if !can_update && topic.root_topic_id.is_none() && !call.params.has("assignment") {
        return Ok(unauthorized(&call));
    }
    // `authorized_action` on the assignment for any `assignment` param: `:create` on a
    // new one, `:update` on the topic's own
    if call.params.has("assignment") {
        let right = if topic.assignment_id.is_some() { "manage_assignments_edit" } else { "manage_assignments_add" };
        if !perm.ask(|p| context_can(p, &ctx, Some(UserId(me)), right)).await? {
            return Ok(unauthorized(&call));
        }
    }

    // apply_assignment_parameters is skipped for child topics. A graded
    // topic saved without assignment parameters still runs update_assignment.
    let mut assignment_param = match call.params.value("assignment") {
        None | Some(api::Param::Null) => topic.assignment_id.map(|_| indexmap::IndexMap::new()),
        Some(api::Param::Hash(p)) => Some(p.clone()),
        Some(v) => return Err(Fallback::no_method_on("key?", v)),
    };
    let nested_group = assignment_param.as_mut().and_then(|ap| ap.shift_remove("group_category_id"));
    let group_category_raw = call.params.get("group_category_id").or_else(|| nested_group.as_ref()?.text());
    let mut new_group_category = None;
    let prefer_date = |key: &str| assignment_param.as_ref().is_some_and(|ap| ap.contains_key(key));
    let mut adding = None;
    let mut removing_plan = None;
    let graded = match (topic.assignment_id, assignment_param.as_ref()) {
        _ if topic.root_topic_id.is_some() => None,
        (Some(id), Some(ap)) if !assignment_requested(ap) => {
            removing_plan = Some(
                crate::routes::graphql::plan_graded_remove(&call, &serde_json::Map::new(), id, topic.id).await?,
            );
            None
        }
        (Some(id), Some(ap)) => Some((id, ap.clone())),
        (None, Some(ap)) if assignment_requested(ap) => {
            adding = Some(ap.clone());
            None
        }
        _ => None,
    };
    // `apply_attachment_parameters` only acts on these params; an existing
    // attachment is otherwise left alone (see the publish sync check below).
    let mut invalid_upload = None;
    let mut remove_attachment = false;
    let upload = call.params.value("attachment").filter(|v| !matches!(v, api::Param::Bool(false)) && !v.blank());
    if upload.is_some() || (call.params.has("remove_attachment") && topic.attachment_id.is_some()) {
        let can_attach = perm.ask(|p| {
            let dt = &p.facts.coursework.discussion_topics[&topic.id];
            p.grants(dt, Some(UserId(me)), "attach")
        }).await?;
        if can_attach {
            match upload {
                Some(v @ (api::Param::Hash(_) | api::Param::Bool(true))) => return Err(Fallback::no_method_on("size", v)),
                Some(v) => invalid_upload = Some(v),
                None => remove_attachment = true,
            }
        }
    }
    // a group's child topic: decided once `only_pinning` is known
    let child_topic = topic.root_topic_id.is_some();
    if !can_update && !child_topic {
        return Ok(unauthorized(&call));
    }

    let site_admin = crate::site_admin::id(&call.ctx).await?;
    let fenv = canvas_flags::Env {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: call.ctx.app.test_mode,
    };
    let root_target = canvas_flags::Target::existing(
        &fenv,
        canvas_db::feature_flags::ContextRef::Account(call.ctx.domain_root_account.id),
    )
    .await?;
    let default_disc_opts = fenv.feature_enabled(&root_target, "default_discussion_options").await?;
    let (can_edit_anon, can_edit_opts, can_edit_views) = if default_disc_opts && matches!(ctx, ResolvedContext::Course(_)) {
        perm.ask(|p| {
            let u = Some(UserId(me));
            (
                context_can(p, &ctx, u, "edit_discussion_anonymity"),
                context_can(p, &ctx, u, "edit_discussion_options"),
                context_can(p, &ctx, u, "edit_discussion_views"),
            )
        })
        .await?
    } else {
        (true, true, true)
    };
    let param_allowed = |k: &str| match k {
        "anonymous_state" => can_edit_anon,
        "discussion_type"
        | "require_initial_post"
        | "podcast_enabled"
        | "podcast_has_student_posts"
        | "allow_rating"
        | "only_graders_can_rate"
        | "expanded"
        | "expanded_locked" => can_edit_opts,
        "sort_order" | "sort_order_locked" => can_edit_views,
        _ => true,
    };

    let is_group = matches!(ctx, ResolvedContext::Group(_));
    let is_ann = topic.is_announcement();

    let allowed_non_pinned: &[&str] = if is_group {
        &[
            "title",
            "message",
            "discussion_type",
            "podcast_enabled",
            "todo_date",
            "allow_rating",
            "only_graders_can_rate",
            "sort_by_rating",
            "anonymous_state",
            "is_anonymous_author",
        ]
    } else {
        &[
            "title",
            "message",
            "discussion_type",
            "delayed_post_at",
            "lock_at",
            "podcast_enabled",
            "podcast_has_student_posts",
            "require_initial_post",
            "todo_date",
            "group_category_id",
            "allow_rating",
            "only_graders_can_rate",
            "sort_by_rating",
            "anonymous_state",
            "is_anonymous_author",
        ]
    };
    let only_pinning = !allowed_non_pinned.iter().any(|k| param_allowed(k) && call.params.has(k));
    if child_topic && !(if only_pinning { can_update_root } else { can_update }) {
        return Ok(unauthorized(&call));
    }

    // Announcement locked normalization (`discussion_topics_controller.rb:1535-1548`)
    let ann_locked_param: Option<bool> = if is_ann {
        Some(
            if call.params.get("lock_comment").is_some_and(|s| !s.is_empty()) {
                call.params.boolean("lock_comment")
            } else if call.params.get("locked").is_some_and(|s| !s.is_empty()) {
                call.params.boolean("locked")
            } else {
                false
            },
        )
    } else if call.params.has("locked") {
        Some(call.params.boolean("locked"))
    } else {
        None
    };

    let mut errors = Map::new();

    if let (ResolvedContext::Course(c), Some(raw)) = (&ctx, group_category_raw) {
        let id = crate::api::find::find_id(raw)?;
        if id != topic.group_category_id || id.is_none() {
            let can_set = perm.ask(|p| context_can(p, &ctx, Some(UserId(me)), "manage_groups_add")).await?;
            if !can_set {
                errors.insert("group".into(), json!("You cannot set a grouped discussion as a student."));
            } else if is_ann {
                errors.insert("group".into(), json!("You cannot use grouped discussion on an announcement."));
            } else if !ddb::topic_can_unpublish(pool, c.id, topic.id, topic.assignment_id, topic.root_topic()).await? {
                errors.insert("group".into(), json!("You cannot change grouping on a discussion with replies."));
            } else {
                let id = id.ok_or(Fallback::NOT_FOUND)?;
                new_group_category = Some(ddb::course_group_category(pool, c.id, id).await?.ok_or(Fallback::NOT_FOUND)?);
            }
        }
    }

    // `anonymous_state` update (`discussion_topics_controller.rb:1406-1415, 1483-1490`)
    let new_anonymous_state: Option<String> = if can_edit_anon && call.params.has("anonymous_state") {
        let req_anon = match call.params.get("anonymous_state") {
            None | Some("") => None,
            Some(s) => Some(s.to_string()),
        };
        if req_anon.is_some() && is_group {
            errors.insert(
                "anonymous_state".into(),
                json!("Group discussions cannot be anonymous."),
            );
        }
        if req_anon != topic.anonymous_state {
            let sub_cnt = ddb::subentry_counts_by_topic(pool, &[topic.id])
                .await?
                .into_iter()
                .next()
                .map(|(_, c)| c)
                .unwrap_or(0);
            if sub_cnt > 0 {
                errors.insert(
                    "anonymous_state".into(),
                    json!({ "message": "Anonymity settings are locked due to a posted reply" }),
                );
            }
        }
        req_anon
    } else {
        topic.anonymous_state.clone()
    };

    // `specific_sections` update (`discussion_topics_controller.rb:1348-1387, 1491, 1527-1528`)
    let (new_is_section_specific, replace_sections, new_section_ids) =
        if call.params.has("specific_sections") {
            let (is_spec, sids) =
                parse_and_validate_specific_sections(&call, pool, &ctx, me, &mut errors).await?;
            // A persisted association validates and saves its join records
            // immediately. Invalid joins raise RecordInvalid (422).
            if is_spec && ddb::course_section_ids_in_course(pool, ctx.id(), &sids).await?.len() != sids.len() {
                let message = "Section does not belong to course for this discussion topic";
                return Ok(call.enc.render(StatusCode::UNPROCESSABLE_ENTITY, json!({
                    "errors": [{"field": "course_section_id", "message": message, "error_code": message}]
                })));
            }
            (is_spec, true, sids)
        } else {
            if topic.is_section_specific {
                let ids = ddb::topic_section_visibility_ids(pool, topic.id).await?;
                verify_section_visibility(pool, &ctx, me, &ids, &mut errors).await?;
            }
            (topic.is_section_specific, false, vec![])
        };

    // Title
    let mut update_title_too_long = false;
    let new_title: String = if let Some(rt) = call.params.get("title") {
        if rt.chars().count() > 255 {
            update_title_too_long = true;
        }
        if rt.trim().is_empty() {
            "No Title".to_string()
        } else {
            rt.to_string()
        }
    } else {
        topic.title.clone().unwrap_or_else(|| "No Title".to_string())
    };
    let title_changed = topic.title.as_deref() != Some(new_title.as_str());

    // Message
    let mut update_blank_ann_msg = false;
    let mut update_message_too_long = false;
    let (new_message, message_changed) = if let Some(m) = call.params.get("message") {
        let (clean_m, too_long) = sanitize_topic_message_html(&call, m, TOPIC_MESSAGE_MAX_CHARS).await?;
        update_message_too_long = too_long;
        if is_ann && (m.trim().is_empty() || clean_m.trim().is_empty()) {
            update_blank_ann_msg = true;
        }
        let changed = topic.message.as_deref() != Some(clean_m.as_str());
        (Some(clean_m), changed)
    } else {
        (topic.message.clone(), false)
    };

    let content_changed = title_changed || message_changed;

    // discussion_type
    let mut update_invalid_disc_type = false;
    let new_discussion_type: String = if !can_edit_opts || (is_ann && ann_locked_param == Some(true)) {
        topic
            .discussion_type
            .clone()
            .unwrap_or_else(|| "not_threaded".to_string())
    } else if let Some(dt) = call.params.get("discussion_type").filter(|s| !s.is_empty()) {
        if !matches!(dt, "side_comment" | "threaded" | "not_threaded") {
            update_invalid_disc_type = true;
            topic
                .discussion_type
                .clone()
                .unwrap_or_else(|| "not_threaded".to_string())
        } else {
            dt.to_string()
        }
    } else {
        topic
            .discussion_type
            .clone()
            .unwrap_or_else(|| "not_threaded".to_string())
    };

    let mut new_sort_order = topic.sort_order.clone();
    if can_edit_views {
        if let Some(so) = call.params.get("sort_order") {
            if matches!(so, "asc" | "desc") {
                new_sort_order = so.to_string();
            } else {
                errors.insert("sort_order".into(), json!("Sort order type not valid"));
            }
        }
    }
    let new_sort_order_locked = if can_edit_views && call.params.has("sort_order_locked") {
        call.params.boolean("sort_order_locked")
    } else {
        topic.sort_order_locked
    };
    let new_expanded = if can_edit_opts && call.params.has("expanded") {
        call.params.boolean("expanded")
    } else {
        topic.expanded
    };
    let new_expanded_locked = if can_edit_opts && call.params.has("expanded_locked") {
        call.params.boolean("expanded_locked")
    } else {
        topic.expanded_locked
    };

    // Podcast / rating / require_initial_post
    let mut new_podcast_has_student = topic.podcast_has_student_posts;
    let mut new_podcast_enabled = topic.podcast_enabled;
    if can_edit_opts && can_moderate {
        if !is_group && call.params.has("podcast_has_student_posts") {
            new_podcast_has_student = call.params.boolean("podcast_has_student_posts");
            if new_podcast_has_student {
                new_podcast_enabled = true;
            }
        }
        if call.params.has("podcast_enabled") {
            new_podcast_enabled = call.params.boolean("podcast_enabled") || new_podcast_has_student;
        }
    }
    let new_require_initial_post = if can_edit_opts
        && !is_group
        && !(is_ann && ann_locked_param == Some(true))
        && call.params.has("require_initial_post")
    {
        call.params.boolean("require_initial_post")
    } else {
        topic.require_initial_post
    };
    let new_allow_rating = if can_edit_opts && call.params.has("allow_rating") {
        call.params.boolean("allow_rating")
    } else {
        topic.allow_rating
    };
    let new_only_graders_can_rate = if can_edit_opts && call.params.has("only_graders_can_rate") {
        call.params.boolean("only_graders_can_rate")
    } else {
        topic.only_graders_can_rate
    };
    let new_sort_by_rating = if call.params.has("sort_by_rating") {
        call.params.boolean("sort_by_rating")
    } else {
        topic.sort_by_rating
    };
    let sort_by_rating_changed = new_sort_by_rating != topic.sort_by_rating;

    // Dates: `process_future_date_parameters`, cast in the request's `Time.zone`
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let (mut new_delayed_post_at, mut new_unlock_at, delayed_changed) =
        if !is_group && call.params.has("delayed_post_at") {
            let parsed = if prefer_date("unlock_at") { None } else { parse_optional_dt(&zone, call.params.get("delayed_post_at"), now) };
            let changed = parsed != topic.delayed_post_at || parsed != topic.unlock_at;
            (parsed, parsed, changed)
        } else {
            (topic.delayed_post_at, topic.unlock_at, false)
        };
    let (mut new_lock_at, lock_at_changed) = if !is_group && call.params.has("lock_at") {
        let parsed = if prefer_date("lock_at") { None } else { parse_optional_dt(&zone, call.params.get("lock_at"), now) };
        // `discussion_topics_controller.rb:1744`: same second -> treat as unchanged
        let same_sec = match (parsed, topic.lock_at) {
            (Some(a), Some(b)) => a.and_utc().timestamp() == b.and_utc().timestamp(),
            (None, None) => true,
            _ => false,
        };
        if same_sec {
            (topic.lock_at, false)
        } else {
            (parsed, true)
        }
    } else {
        (topic.lock_at, false)
    };

    let new_todo_date = if call.params.has("todo_date") {
        if call.params.get("todo_date").is_some_and(|s| !s.is_empty()) {
            if !can_manage_content {
                errors.insert(
                    "todo_date".into(),
                    json!("You do not have permission to add this topic to the student to-do list."),
                );
                topic.todo_date
            } else {
                parse_optional_dt(&zone, call.params.get("todo_date"), now)
            }
        } else {
            None
        }
    } else {
        topic.todo_date
    };

    let mut new_ws = topic.workflow_state.clone();
    let mut new_locked = topic.locked;
    let mut new_posted_at = topic.posted_at;
    let mut new_last_reply_at: Option<chrono::NaiveDateTime> = None;

    let effective_delayed = new_unlock_at.or(new_delayed_post_at);
    let should_not_post_yet = effective_delayed.is_some_and(|d| d > now);
    let should_lock_yet = new_lock_at.is_some_and(|d| d < now);
    if delayed_changed || lock_at_changed {
        new_ws = if should_not_post_yet {
            "post_delayed".to_string()
        } else {
            "active".to_string()
        };
        new_locked = should_lock_yet;
    }

    // `process_lock_parameters`
    if !lock_at_changed {
        if let Some(should_lock) = ann_locked_param {
            if should_lock != new_locked {
                if should_lock {
                    // `lock` raises `LockBeforeDueDate` unless `can_lock?` (assignment and
                    // checkpoint due dates)
                    if let Some(asg_id) = topic.assignment_id {
                        let can_lock = match ddb::assignment_due_at_and_checkpoints(pool, asg_id).await? {
                            Some((Some(due), _)) if due > now => false,
                            Some((_, true)) => canvas_db::graphql_w12_writes::ordered_checkpoints(pool, asg_id)
                                .await?.iter().all(|cp| cp.due_at.is_none_or(|due| due <= now)),
                            _ => true,
                        };
                        // `LockBeforeDueDate` rolls the update's transaction back: a 500
                        // and an ErrorReport, before anything is written
                        if !can_lock {
                            let class = "DiscussionTopic::Errors::LockBeforeDueDate";
                            let Some(raw) = &raw else {
                                return Err(Fallback::raised(class, class.to_string()));
                            };
                            let ctx_tag = match &ctx {
                                ResolvedContext::Course(c) => ("Course", c.id),
                                ResolvedContext::Group(g) => ("Group", g.id),
                            };
                            return raw
                                .raised(&call, "vice", class, class, axum::http::StatusCode::INTERNAL_SERVER_ERROR, "internal_server_error", Some(ctx_tag))
                                .await;
                        }
                    }
                    new_locked = true;
                } else {
                    new_lock_at = None;
                    new_locked = false;
                    if new_ws == "locked" {
                        new_ws = "active".to_string();
                    }
                }
            }
        }
    }

    // `process_published_parameters`
    let cur_published = if is_ann {
        new_ws != "unpublished" && new_ws != "post_delayed"
    } else {
        new_ws != "unpublished"
    };
    if call.params.has("published") {
        let should_pub = call.params.boolean("published");
        if should_pub != cur_published {
            if should_pub {
                new_ws = if should_not_post_yet {
                    "post_delayed".to_string()
                } else {
                    "active".to_string()
                };
                // `publish` stamps both
                new_posted_at = Some(now);
                new_last_reply_at = Some(now);
            } else if can_moderate {
                new_ws = "unpublished".to_string();
            } else {
                errors.insert(
                    "published".into(),
                    json!("You do not have permission to set this topic to draft state."),
                );
            }
        }
    }

    // Validate draft state change
    if new_ws != topic.workflow_state && new_ws == "unpublished" {
        if is_ann {
            return Ok(call.enc.render(
                StatusCode::BAD_REQUEST,
                json!({
                    "errors": {
                        "published": [{
                            "attribute": "workflow_state",
                            "type": "This topic cannot be set to draft state because it is an announcement.",
                            "message": "This topic cannot be set to draft state because it is an announcement."
                        }]
                    }
                }),
            ));
        }
        if let ResolvedContext::Course(c) = &ctx {
            let can_unpub = ddb::topic_can_unpublish(pool, c.id, topic.id, None, false).await?;
            if !can_unpub {
                return Ok(call.enc.render(
                    StatusCode::BAD_REQUEST,
                    json!({
                        "errors": {
                            "published": [{
                                "attribute": "workflow_state",
                                "type": "This topic cannot be set to draft state because it contains posts.",
                                "message": "This topic cannot be set to draft state because it contains posts."
                            }]
                        }
                    }),
                ));
            }
        }
    }

    if !errors.is_empty() {
        return Ok(call
            .enc
            .render(StatusCode::BAD_REQUEST, json!({ "errors": errors })));
    }

    // ActiveRecord model validations (run on `@topic.update`)
    let mut model_errors = Map::new();
    if update_invalid_disc_type {
        model_errors.insert(
            "discussion_type".into(),
            json!([{ "attribute": "discussion_type", "message": "is not included in the list", "type": "inclusion" }]),
        );
    }
    if update_message_too_long {
        model_errors.insert("message".into(), message_too_long_error(TOPIC_MESSAGE_MAX_CHARS));
    }
    if update_title_too_long {
        model_errors.insert(
            "title".into(),
            json!([{ "attribute": "title", "message": "is too long (maximum is 255 characters)", "type": "too_long" }]),
        );
    }
    if update_blank_ann_msg {
        model_errors.insert(
            "message".into(),
            json!([{ "attribute": "message", "message": "can't be blank", "type": "blank" }]),
        );
    }
    if new_expanded_locked && !new_expanded {
        model_errors.insert(
            "expanded_locked".into(),
            json!([{
                "attribute": "expanded_locked",
                "message": "Cannot lock a collapsed discussion",
                "type": "Cannot lock a collapsed discussion"
            }]),
        );
    }
    validate_topic_context(
        &call, &ctx, is_ann, (new_is_section_specific && replace_sections).then_some(new_section_ids.as_slice()),
        new_group_category.or(topic.group_category_id).is_some(), &mut model_errors,
    ).await?;
    let section_error = "Discussion assignments cannot be section-specific";
    if new_is_section_specific && graded.is_some() {
        model_errors.insert("is_section_specific".into(), json!([{
            "attribute": "is_section_specific", "message": section_error, "type": section_error,
        }]));
    }
    if !model_errors.is_empty() {
        if replace_sections && new_is_section_specific {
            let mut tx = pool.begin().await?;
            ddb::replace_topic_sections(&mut tx, topic.id, &new_section_ids, now).await?;
            tx.commit().await?;
        }
        return Ok(call
            .enc
            .render(StatusCode::BAD_REQUEST, json!({ "errors": model_errors })));
    }

    // `respect_context_lock_rules`
    if is_ann && !new_locked {
        if let ResolvedContext::Course(c) = &ctx {
            new_locked = course_locks_all_announcements(pool, c.id).await?;
        }
    }
    let sync_attachment_locked =
        topic.attachment_id.is_some() && (new_ws != topic.workflow_state || new_locked != topic.locked);

    // Check broadcast & stream triggers before writing!
    let check_state = if is_ann { "post_delayed" } else { "unpublished" };
    let became_active = topic.workflow_state == check_state && new_ws == "active";
    let should_send_to_stream = !matches!(new_ws.as_str(), "unpublished" | "post_delayed")
        && !should_not_post_yet && topic.cloned_item_id.is_none()
        && !(topic.root_topic_id.is_some() && topic.group_category_id.is_some())
        && !ddb::topic_in_unpublished_module(pool, topic.id).await?
        && !ddb::topic_locked_by_module(pool, topic.id, now).await?;
    let existing_sections = if topic.is_section_specific {
        ddb::topic_section_visibility_ids(pool, topic.id).await?
    } else {
        vec![]
    };
    let sections = new_is_section_specific.then_some(if replace_sections {
        new_section_ids.as_slice()
    } else {
        existing_sections.as_slice()
    });
    let sections_changed = if new_is_section_specific {
        replace_sections && (existing_sections.len() != new_section_ids.len()
            || existing_sections.iter().any(|s| !new_section_ids.contains(s)))
    } else {
        topic.is_section_specific
    };
    // A published topic's stream is regenerated on edits, even when
    // readers are restricted to administrators by an elapsed lock date.
    let stream_recips = if should_send_to_stream && (became_active || content_changed) {
        match &ctx {
            ResolvedContext::Course(c) if new_lock_at.is_some_and(|l| l < now) => {
                Some(canvas_db::assignments_submittable::course_participating_admin_ids(pool, c.id).await?)
            }
            _ => Some(super::topic_stream::topic_active_participants(
                pool, &ctx, topic.user_id.unwrap_or(me), sections, now,
            ).await?),
        }
    } else {
        None
    };
    let sync_announcement = if is_ann && matches!(&ctx, ResolvedContext::Course(_))
        && should_send_to_stream && (became_active || sections_changed)
    {
        Some(announcement_participant_ids(pool, &ctx, sections, now).await?)
    } else {
        None
    };
    let publish_broadcast = if became_active && super::topic_stream::topic_notifications_exist(pool).await? {
        match &ctx {
            ResolvedContext::Course(c) if !canvas_db::notify_store::course_available(pool, c.id).await? => None,
            ResolvedContext::Course(c) if is_ann => crate::notifications::plan_announcement_sections(
                pool,
                &crate::notifications::AnnouncementFacts {
                    course_id: c.id,
                    root_account_id: c.root_account_id,
                    author: topic.user_id,
                    locked: new_locked,
                    section_specific: new_is_section_specific,
                    message: new_message.as_deref(),
                    admins_only: should_lock_yet,
                },
                sections,
            ).await?.map(TopicCreateBroadcast::Announcement),
            ResolvedContext::Course(c) => {
                let scope = crate::notifications::TopicScope { sections, admins_only: should_lock_yet };
                // Assignment visibility still reads the unpublished DB row
                // here. A full-course assignment will be visible on publish.
                let visible = if adding.is_some() || (graded.is_some()
                    && !canvas_db::graphql_wave7::has_active_overrides_for_topic(pool, topic.id).await?) {
                    Some(canvas_db::notify_store::course_participants_by_date(pool, c.id).await?)
                } else if graded.is_some() || canvas_db::graphql_wave7::has_active_overrides_for_topic(pool, topic.id).await? {
                    let mut published = canvas_db::graphql_discussions::find_topic(pool, topic.id).await?.ok_or(Fallback::NOT_FOUND)?;
                    published.workflow_state = new_ws.clone();
                    published.delayed_post_at = new_delayed_post_at;
                    published.lock_at = new_lock_at;
                    Some(super::topic_stream::participants_with_visibility(pool, &ctx, &published, now).await?)
                } else {
                    None
                };
                crate::notifications::plan_visible_topic(pool, c.id, c.root_account_id, topic.user_id, new_message.as_deref(), scope, visible.as_deref())
                    .await?.map(TopicCreateBroadcast::Topic)
            }
            ResolvedContext::Group(g) if is_ann && g.context_type == "Course" => {
                group_announcement(pool, g.id, g.context_id, g.root_account_id, topic.user_id, new_locked, new_message.as_deref()).await?
            }
            ResolvedContext::Group(g) if g.context_type == "Course" => {
                if canvas_db::notify_store::course_available(pool, g.context_id).await? {
                    crate::notifications::plan_new_group_topic(pool, g.id, g.context_id, g.root_account_id, topic.user_id, new_message.as_deref())
                        .await?
                        .map(TopicCreateBroadcast::Topic)
                } else {
                    None
                }
            }
            ResolvedContext::Group(_) => None,
        }
    } else {
        None
    };
    // `clear_non_applicable_stream_items`: everything goes when the topic is unpublished,
    // or an announcement is pushed back. Otherwise a section change drops the instances
    // of users who are no longer `participants` (a module lock's clear isn't ported);
    // else nothing.
    let clear_all_streams = (new_ws == "unpublished" && topic.workflow_state != "unpublished")
        || (is_ann && should_not_post_yet && delayed_changed);
    let has_stream_items = ddb::topic_has_stream_items(pool, topic.id).await?;
    let mut partial_clear_keep: Option<Vec<i64>> = None;
    if has_stream_items && !clear_all_streams {
        // `lock = locked_by_module?`: every active module tag waits on its unlock date.
        // Then each instance whose user `locked_by_module_item?` goes, per the modules
        // area's lock evaluation
        let module_locked = ddb::topic_locked_by_module(pool, topic.id, now).await?;
        if module_locked {
            let keep = unlocked_stream_users(&call, &ctx, topic.id, false).await?;
            partial_clear_keep = Some(keep);
        }
        if sections_changed {
            // `participants`: course participants by date with section visibility, plus
            // the author, as `topic_stream_recipients` works them out
            let participants = super::topic_stream::topic_stream_participants(pool, &ctx, topic.user_id, sections, now).await?;
            partial_clear_keep = Some(match partial_clear_keep.take() {
                Some(k) => k.into_iter().filter(|u| participants.contains(u)).collect(),
                None => participants,
            });
        }
    }
    let clear_streams = has_stream_items && clear_all_streams;

    let after_position = position_after(&call, pool, &ctx, can_moderate).await?;
    // Pinning (`process_pin_parameters`)
    let mut new_pinned = topic.pinned;
    let mut new_position = topic.position;
    if call.params.has("pinned") {
        let want_pin = call.params.boolean("pinned");
        if want_pin != topic.pinned {
            new_pinned = want_pin;
            new_position = if want_pin {
                Some(ddb::max_pinned_topic_position(pool, ctx.context_type(), ctx.id()).await? + 1)
            } else {
                None
            };
        }
    }

    let topic_mid = canvas_db::master_courses::content_migration_id(pool, "DiscussionTopic", topic.id).await?;
    // the save's `before_save` moves a midnight `lock_at` to the end of that day
    new_lock_at = fancy_midnight_lock_at(&call, &ctx, new_lock_at).await?;
    let mut mc_changed_cols: Vec<&'static str> = Vec::new();
    if canvas_db::master_courses::is_child_content(topic_mid.as_deref()) {
        if topic.title.as_deref().unwrap_or("") != new_title.as_str() { mc_changed_cols.push("title"); }
        if topic.message.as_deref() != new_message.as_deref() { mc_changed_cols.push("message"); }
        if topic.require_initial_post != new_require_initial_post { mc_changed_cols.push("require_initial_post"); }
        if topic.discussion_type.as_deref().unwrap_or("side_comment") != new_discussion_type.as_str() { mc_changed_cols.push("discussion_type"); }
        if topic.pinned != new_pinned { mc_changed_cols.push("pinned"); }
        if topic.locked != new_locked { mc_changed_cols.push("locked"); }
        if topic.allow_rating != new_allow_rating { mc_changed_cols.push("allow_rating"); }
        if topic.only_graders_can_rate != new_only_graders_can_rate { mc_changed_cols.push("only_graders_can_rate"); }
        if topic.sort_by_rating != new_sort_by_rating { mc_changed_cols.push("sort_by_rating"); }
        if topic.sort_order != new_sort_order { mc_changed_cols.push("sort_order"); }
        if topic.expanded != new_expanded { mc_changed_cols.push("expanded"); }
        if topic.sort_order_locked != new_sort_order_locked { mc_changed_cols.push("sort_order_locked"); }
        if topic.expanded_locked != new_expanded_locked { mc_changed_cols.push("expanded_locked"); }
        if topic.group_category_id != new_group_category { mc_changed_cols.push("group_category_id"); }
        if topic.workflow_state != new_ws { mc_changed_cols.push("workflow_state"); }
        if topic.unlock_at != new_unlock_at { mc_changed_cols.push("unlock_at"); }
        if topic.delayed_post_at != new_delayed_post_at { mc_changed_cols.push("delayed_post_at"); }
        if topic.lock_at != new_lock_at { mc_changed_cols.push("lock_at"); }
        if let Some(msg) = crate::master_courses::check_child_write_restrictions(
            pool,
            topic_mid.as_deref(),
            canvas_db::master_courses::RestrictedModel::DiscussionTopic,
            &mc_changed_cols,
        )
        .await?
        {
            return Ok(call.enc.render(
                StatusCode::BAD_REQUEST,
                crate::master_courses::locked_error_reporter_json(&msg),
            ));
        }
    }

    let new_editor_id = if only_pinning {
        topic.editor_id
    } else {
        Some(me)
    };
    let new_edited_at = if content_changed {
        Some(now)
    } else {
        topic.edited_at
    };

    let rewritten_message = if new_message.is_some() {
        Some(resolve_disc_api_user_content(&call, &ctx, me, new_message.as_deref(), &format!("discussion_topic_{}", topic.id)).await?)
    } else {
        None
    };

    let _ = (&mut new_delayed_post_at, &mut new_unlock_at);
    let ucreq = crate::user_content::Req::from(&call);
    let associations = if message_changed {
        Some(
            crate::user_content::plan_associations(
                &ucreq,
                new_message.as_deref(),
                &crate::user_content::Owner {
                    class: "DiscussionTopic",
                    id: Some(topic.id),
                    context: Some((ctx.context_type(), ctx.id())),
                    root_account_id: Some(topic.root_account_id),
                    concern: None,
                },
                Some(me),
            )
            .await?,
        )
    } else {
        None
    };
    if new_is_section_specific && adding.is_some() {
        return Ok(call.enc.render(StatusCode::UNPROCESSABLE_ENTITY, json!({
            "errors": [{"field": "is_section_specific", "message": section_error, "error_code": section_error}],
        })));
    }
    let subtopics = if topic.group_category_id.is_some() || new_group_category.is_some() {
        Some(plan_subtopics(pool, topic.id, Some(&new_title), new_group_category).await?)
    } else {
        None
    };
    let root_subtopics = match topic.root_topic_id {
        Some(root_id) => Some(plan_subtopics(pool, root_id, None, None).await?),
        None => None,
    };
    if let Some(upload) = invalid_upload {
        return Err(Fallback::no_method_on("rewind", upload));
    }
    if let Some(ap) = &adding {
        run_graded_topic_create(&call, ctx.id(), Some(topic.id), ap, &new_title, new_ws != "unpublished", new_message.as_deref(), now).await?;
    }
    if let Some((asg_id, ap)) = &graded {
        let published = new_ws != "unpublished";
        if !call.params.has("assignment") && !content_changed && topic.published() == published {
            // A sync save with no changed assignment attributes still touches
            // the assignment group and course, including for checkpoint parents.
            canvas_db::assignments_store::touch_assignment_group_of(pool, *asg_id, now).await?;
            canvas_db::assignments_store::touch_course(pool, ctx.id(), now).await?;
        } else {
            run_graded_topic_update(&call, ctx.id(), *asg_id, topic.id, ap, &new_title, published, new_message.as_deref())
                .await.map_err(Fallback::after_write)?;
        }
    }
    // write-safety: the db helper, not graphql's update_discussion_topic
    ddb::update_discussion_topic(
        pool,
        &ddb::UpdateTopicInput {
            remove_attachment,
            id: topic.id,
            context_type: ctx.context_type(),
            context_id: ctx.id(),
            title: &new_title,
            message: new_message.as_deref(),
            workflow_state: &new_ws,
            discussion_type: &new_discussion_type,
            delayed_post_at: new_delayed_post_at,
            unlock_at: new_unlock_at,
            lock_at: new_lock_at,
            todo_date: new_todo_date,
            posted_at: new_posted_at,
            last_reply_at: new_last_reply_at,
            editor_id: new_editor_id,
            edited_at: new_edited_at,
            podcast_enabled: new_podcast_enabled,
            podcast_has_student_posts: new_podcast_has_student,
            require_initial_post: new_require_initial_post,
            pinned: new_pinned,
            position: new_position,
            locked: new_locked,
            allow_rating: new_allow_rating,
            only_graders_can_rate: new_only_graders_can_rate,
            sort_by_rating: new_sort_by_rating,
            sort_order: &new_sort_order,
            sort_order_locked: new_sort_order_locked,
            expanded: new_expanded,
            expanded_locked: new_expanded_locked,
            anonymous_state: new_anonymous_state.as_deref(),
            is_section_specific: new_is_section_specific,
            replace_sections,
            section_ids: &new_section_ids,
            // A nested grade change alone leaves the topic's timestamp intact.
            now,
            topic_updated_at: if only_pinning && graded.is_some() && new_group_category.is_none()
                && new_ws == topic.workflow_state && new_pinned == topic.pinned
                && new_locked == topic.locked && !remove_attachment && !replace_sections
                && !call.params.has("sort_order") && !call.params.has("expanded")
            {
                topic.updated_at
            } else {
                now
            },
        },
    )
    .await?;
    crate::master_courses::mark_downstream_if_child(
        pool,
        "DiscussionTopic",
        topic.id,
        topic_mid.as_deref(),
        canvas_db::master_courses::RestrictedModel::DiscussionTopic,
        &mc_changed_cols,
        false,
        now,
    )
    .await?;
    if let Some(plan) = &removing_plan {
        crate::routes::graphql::finish_graded_remove(
            &call,
            plan,
            topic.id,
            topic.root_account_id,
            &new_title,
            new_message.as_deref(),
            false,
            now,
        )
        .await?;
    }
    if let Some(a) = &associations {
        a.apply(&ucreq, topic.id).await?;
    }

    if remove_attachment {
        if let Some(id) = topic.attachment_id {
            canvas_db::files_store::soft_delete_attachment(pool, id, now).await?;
        }
    } else if sync_attachment_locked {
        if let Some(att_id) = topic.attachment_id {
            let att_locked = new_ws == "unpublished"
                || new_delayed_post_at.is_some_and(|d| d > now)
                || new_lock_at.is_some_and(|d| d < now);
            ddb::sync_attachment_publish_state(pool, att_id, att_locked, now).await?;
        }
    }

    if can_moderate {
        apply_positioning_params(&call, pool, &ctx, after_position, topic.id, now)
            .await
            .map_err(crate::api::Fallback::after_write)?;
    }
    if let Some(keep) = &partial_clear_keep {
        ddb::delete_topic_stream_instances_except(pool, topic.id, keep).await?;
    }
    if clear_streams {
        clear_topic_stream_items(&call, pool, topic.id, now).await?;
    }
    if let Some(users) = sync_announcement {
        ddb::sync_announcement_participants(pool, topic.id, topic.root_account_id, &users, sections_changed, now).await?;
    }
    if is_ann && new_ws == "active" && topic.workflow_state != "active" {
        observer_alerts(pool, &ctx, topic.id, now).await.map_err(Fallback::after_write)?;
    }
    if let Some(recips) = &stream_recips {
        let zone = crate::time_parse::request_zone(&call.ctx).await?;
        let times = crate::routes::graphql::StreamTimes::Fresh(&zone);
        super::topic_stream::upsert_topic_stream_item_as(pool, &ctx, topic.id, recips, now, times, Some(&call.params))
            .await
            .map_err(crate::api::Fallback::after_write)?;
    }
    if let Some(cat) = new_group_category {
        ddb::set_topic_group_category(pool, topic.id, cat, now).await?;
        let jan_2000 = chrono::NaiveDate::from_ymd_opt(2000, 1, 1).unwrap().and_time(chrono::NaiveTime::MIN);
        ddb::default_subtopics_refreshed_at(pool, topic.id, zone.local_to_utc(jan_2000)).await?;
    }
    if let Some(plan) = &subtopics {
        ddb::refresh_subtopics(pool, topic.id, plan, now)
            .await
            .map_err(crate::api::Fallback::after_write)?;
    }
    // `@topic.root_topic.try(:save)`: no changes, but `after_save` still syncs the
    // children and touches the course
    if let Some(plan) = &root_subtopics {
        let root_id = topic.root_topic_id.expect("child topic");
        ddb::refresh_subtopics(pool, root_id, plan, now)
            .await
            .map_err(crate::api::Fallback::after_write)?;
        if let ResolvedContext::Group(g) = &ctx {
            if g.context_type == "Course" {
                canvas_db::modules_rows::touch_course(pool, g.context_id, now).await?;
            }
        }
    }

    if delayed_changed {
        if let Some(run_at) = new_delayed_post_at {
            enqueue_delayed_post_job(pool, topic.id, topic.is_announcement(), run_at, now).await?;
        }
    }
    if sort_by_rating_changed && ddb::find_materialized_view(pool, topic.id).await?.is_some() {
        super::entries::enqueue_materialized_view_update(pool, topic.id, canvas_jobs::ruby::Sender::Other, now).await?;
    }
    if let Some(b) = publish_broadcast {
        b.send(&call, topic.id, &new_title, new_message.as_deref(), now).await.map_err(Fallback::after_write)?;
    }

    // `process_discussion_topic` logs the save as participation
    super::log_topic_participate(pool, &ctx, me, topic.id, Some(&new_title), now).await.map_err(Fallback::after_write)?;
    render_saved_topic(&call, &ctx, topic.id, me, now, rewritten_message).await.map_err(Fallback::after_write)
}

/// `api_user_content(topic.message, context, location: topic.asset_string)`.
/// A record not saved yet renders with id 0, to find a fallback before writing.
pub(crate) async fn resolve_disc_api_user_content(
    call: &Call,
    ctx: &ResolvedContext,
    me: i64,
    html: Option<&str>,
    location: &str,
) -> Result<Option<String>, Fallback> {
    let Some(html) = html else {
        return Ok(None);
    };
    let table = if ctx.context_type() == "Group" { "groups" } else { "courses" };
    let c = crate::user_content::Content {
        ctx_type: ctx.context_type(),
        ctx_id: ctx.id(),
        media_ctx: Some((table, ctx.id())),
        location: Some(location),
        viewer: Some(me),
        is_public: false,
    };
    crate::user_content::rewrite(call, html, &c).await.map(Some)
}

/// `@context.try(:usage_rights_required?)`: a group asks its course or account.
async fn context_usage_rights_required(pool: &canvas_db::PgPool, ctx: &ResolvedContext) -> Result<bool, Fallback> {
    use crate::page::env_helpers::{account_inherited_bool, course_inherited_bool};
    use canvas_db::page_env_store::{account_chain_settings, course_env};
    if let Some(course_id) = super::module_action::context_course_id(ctx) {
        let Some(cenv) = course_env(pool, course_id).await? else {
            return Ok(false);
        };
        let chain = account_chain_settings(pool, cenv.account_id).await?;
        return Ok(course_inherited_bool(cenv.settings.as_deref(), &chain, "usage_rights_required", false));
    }
    match ctx {
        ResolvedContext::Group(g) if g.context_type == "Account" => {
            let chain = account_chain_settings(pool, g.context_id).await?;
            Ok(account_inherited_bool(&chain, "usage_rights_required", false))
        }
        _ => Ok(false),
    }
}

async fn render_saved_topic(
    call: &Call,
    ctx: &ResolvedContext,
    topic_id: i64,
    me: i64,
    now: chrono::NaiveDateTime,
    rewritten_message: Option<Option<String>>,
) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    let is_course = matches!(ctx, ResolvedContext::Course(_));
    let targs = TopicArgs {
        context: Some(ctx.kind()),
        include_assignment: true,
        include_usage_rights: context_usage_rights_required(pool, ctx).await?,
        override_dates: true,
        include_sections: is_course,
        include_sections_user_count: is_course,
        // `discussion_topic_api_json` for one topic: `user_count` counts enrollments
        batch_mode: false,
        plain_messages: rewritten_message.is_some(),
        ..TopicArgs::default()
    };
    let mut drows = DiscussionRows::load(
        pool,
        &DiscussionNeed {
            course: match ctx.kind() {
                ContextKind::Course(id) => Some(id),
                _ => None,
            },
            group: match ctx.kind() {
                ContextKind::Group(id) => Some(id),
                _ => None,
            },
            topics: vec![topic_id],
            viewer: Some(me),
            include_assignment: true,
            include_sections: is_course,
            include_sections_user_count: is_course,
            // `discussion_topic_api_json` for one topic: `user_count` counts enrollments
        batch_mode: false,
            include_context_enrollment_feed_code: true,
            ..DiscussionNeed::default()
        },
        call.ctx.domain_root_account.id,
        now,
    )
    .await?;
    crate::user_content::prerender_discussions(&call, &mut drows, Some(me)).await;
    let (gs, cw, fs) = drows.policy_scopes(Some(me), call.ctx.domain_root_account.id);
    let mut perm = DiscPerm::load(call, &gs, &cw, &fs).await?;
    let enc_key = encryption_key(call)?;
    let jwt_key = jwt_encryption_key()?;
    let json_val = perm
        .ask(|p| -> Result<Value, Fallback> {
            let v = view(call, p, &drows.base);
            let dv = DiscussionView {
                view: &v,
                rows: &drows,
                encryption_key: enc_key,
                jwt_key,
            };
            let mut obj = dv.discussion_topic_api_json(topic_id, &targs)?;
            if let Some(ref rw) = rewritten_message {
                if !obj.contains_key("lock_info") {
                    obj.insert(
                        "message".into(),
                        match rw {
                            Some(s) => Value::String(s.clone()),
                            None => Value::Null,
                        },
                    );
                }
            }
            Ok(Value::Object(obj))
        })
        .await??;
    Ok(call.json(json_val))
}

async fn enqueue_delayed_post_job(
    pool: &canvas_db::PgPool,
    topic_id: i64,
    is_announcement: bool,
    run_at: chrono::NaiveDateTime,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    let default_shard_id = canvas_db::default_shard_id(pool).await?;
    let job = canvas_jobs::ruby::RubyJob::PerformableMethod(
        // the record's own class (`Announcement` is an STI subclass)
        canvas_jobs::ruby::PerformableMethod::on_record(
            if is_announcement { "Announcement" } else { "DiscussionTopic" },
            topic_id,
            "update_based_on_date",
        )
        .kwargs(vec![(
            "for_blueprint".into(),
            canvas_jobs::ruby::RubyValue::Nil,
        )])
        // `delay(...)` from the topic's own after_save callback
        .sender(canvas_jobs::ruby::Sender::SelfObject),
    );
    let opts = canvas_jobs::ruby::RubyOptions {
        run_at: Some(run_at),
        shard_id: canvas_jobs::ruby::shard_id_from_default(default_shard_id),
        ..canvas_jobs::ruby::RubyOptions::default()
    };
    let mut conn = pool.acquire().await?;
    canvas_jobs::ruby::enqueue(&mut conn, &job, &opts, now)
        .await
        .map_err(Fallback::after_write)?;
    Ok(())
}

/// A datetime attribute assigned a param: `Time.zone.parse` in the request's zone,
/// nil for a blank or unreadable value.
fn parse_optional_dt(zone: &crate::routes::calendar::tz::CalTz, raw: Option<&str>, now: chrono::NaiveDateTime) -> Option<chrono::NaiveDateTime> {
    crate::time_parse::ar_cast(zone, raw?, now)
}

/// `before_save`: `self.lock_at = CanvasTime.fancy_midnight(lock_at&.in_time_zone(context.time_zone))`.
async fn fancy_midnight_lock_at(
    call: &Call,
    ctx: &ResolvedContext,
    lock_at: Option<chrono::NaiveDateTime>,
) -> Result<Option<chrono::NaiveDateTime>, Fallback> {
    let Some(t) = lock_at else { return Ok(None) };
    let pool = call.ctx.app.db.default_pool();
    // `Group#time_zone` delegates to its course or account
    let (course, account, root) = match ctx {
        ResolvedContext::Course(c) => (Some(c.id), c.account_id, c.root_account_id),
        ResolvedContext::Group(g) if g.context_type == "Course" => (Some(g.context_id), g.account_id, g.root_account_id),
        ResolvedContext::Group(g) => (None, g.context_id, g.root_account_id),
    };
    let zone = match course {
        Some(cid) => {
            let tz = canvas_db::quizzes_store::course_time_zone(pool, cid).await?;
            crate::time_parse::course_zone(pool, tz.as_deref(), root).await?
        }
        // `Account#default_time_zone`: its own, else its root account's
        None => {
            let own = canvas_db::accounts::layout(pool, account).await?.and_then(|a| a.default_time_zone);
            let stored = match own {
                Some(z) => Some(z),
                None if account != root => canvas_db::accounts::layout(pool, root).await?.and_then(|a| a.default_time_zone),
                None => None,
            };
            crate::time_parse::account_zone(stored.as_deref())
        }
    };
    let local = zone.utc_to_local(t);
    if local.time() != chrono::NaiveTime::MIN {
        return Ok(Some(t));
    }
    // `end_of_day`, stored to the microsecond
    let eod = local.date().and_hms_micro_opt(23, 59, 59, 999_999).unwrap_or(local);
    Ok(Some(zone.local_to_utc(eod)))
}

/// `DiscussionTopic.maximum_long_text_length`, the topic message's length limit.
pub(crate) const TOPIC_MESSAGE_MAX_CHARS: usize = 511_999;
/// `DiscussionEntry.maximum_text_length`, the entry message's length limit.
pub(crate) const ENTRY_MESSAGE_MAX_CHARS: usize = 65_535;

/// `params[:message] = process_incoming_html_content(params[:message])`, then
/// the model's `CanvasSanitize` on save. A NUL is dropped (or becomes U+FFFD
/// in an attribute) as Gumbo and Sanitize do. The flag is the model's
/// `validates :message, length:` failing on the processed (unsanitized) text.
pub(crate) async fn sanitize_topic_message_html(call: &Call, s: &str, max_chars: usize) -> Result<(String, bool), Fallback> {
    let s = crate::user_content::process_incoming(&crate::user_content::Req::from(call), s).await?;
    let too_long = s.chars().count() > max_chars;
    Ok((crate::user_content::sanitize(&s)?, too_long))
}

pub(crate) async fn sanitize_entry_message_html(call: &Call, s: &str, plaintext: bool) -> Result<(String, bool), Fallback> {
    // plaintext_message= runs on the model, after the controller has
    // rewritten incoming HTML. Its generated links stay absolute.
    let max_chars = ENTRY_MESSAGE_MAX_CHARS;
    if plaintext {
        return Ok((crate::user_content::sanitize_entry(s)?, s.chars().count() > max_chars));
    }
    let s = crate::user_content::process_incoming(&crate::user_content::Req::from(call), s).await?;
    let too_long = s.chars().count() > max_chars;
    Ok((crate::user_content::sanitize_entry(&s)?, too_long))
}

/// The model error a `validates :message, length:` failure adds.
pub(crate) fn message_too_long_error(max_chars: usize) -> Value {
    let max = crate::i18n::delimited("en", max_chars as i64);
    json!([{ "attribute": "message", "message": format!("is too long (maximum is {max} characters)"), "type": "too_long" }])
}

/// `DiscussionTopicsController#destroy` (`DELETE /api/v1/{courses,groups}/:id/discussion_topics/:topic_id`).
pub(crate) async fn destroy(
    call: Call,
    ctx_param: ContextParam,
    topic_raw: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = check_prereqs(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let ctx = match resolve_context(&call, &ctx_param).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let topic_id = parse_local_id(&topic_raw)?;
    Ok(match destroy_topic(&call, &ctx, topic_id, me).await? {
        TopicDestroy::NotFound => call.error(ApiError::NotFound),
        TopicDestroy::Unauthorized => unauthorized(&call),
        TopicDestroy::Deleted { json, .. } => call.json(json),
    })
}

/// What `DiscussionTopicsController#destroy` did with a topic.
pub(crate) enum TopicDestroy {
    /// `all_discussion_topics.find` raised `RecordNotFound`.
    NotFound,
    /// `authorized_action(@topic, :delete)` or `editing_restricted?` refused.
    Unauthorized,
    /// `@topic.destroy` ran: `@topic.as_json(include: { user: { only: :name } })`.
    Deleted { json: Value, is_announcement: bool, title: Option<String> },
}

/// `DiscussionTopicsController#destroy` from the topic lookup on, for the API and
/// the web routes, which render the result differently.
pub(crate) async fn destroy_topic(
    call: &Call,
    ctx: &ResolvedContext,
    topic_id: i64,
    me: i64,
) -> Result<TopicDestroy, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();

    let Some(topic) = ddb::find_topic(pool, ctx.context_type(), ctx.id(), topic_id, false).await? else {
        return Ok(TopicDestroy::NotFound);
    };

    let mut gscope = context_base_scope(&ctx, Some(me));
    if let Some(uid) = topic.user_id {
        gscope.users.push(UserId(uid));
    }
    let cw = CourseworkScope {
        discussion_topics: vec![topic.id],
        assignments: topic.assignment_id.into_iter().collect(),
        ..CourseworkScope::default()
    };
    let mut perm = DiscPerm::load(call, &gscope, &cw, &FilesScope::default()).await?;
    let (ctx_read, can_delete) = perm
        .ask(|p| {
            let u = Some(UserId(me));
            let cr = context_can(p, &ctx, u, "read");
            let dt = &p.facts.coursework.discussion_topics[&topic.id];
            (cr, p.grants(dt, u, "delete"))
        })
        .await?;
    if !ctx_read || !can_delete {
        return Ok(TopicDestroy::Unauthorized);
    }

    let class_name = if topic.is_announcement() {
        "Announcement"
    } else {
        "DiscussionTopic"
    };
    // DiscussionTopic#destroy cascades only from a root topic to an
    // active assignment. Check the full cascade before deleting the topic.
    let assignment = if let (ResolvedContext::Course(c), Some(aid), None) = (ctx, topic.assignment_id, topic.root_topic_id) {
        use canvas_db::assignments_store as store;
        match store::find_active_assignment_meta(pool, c.id, aid).await? {
            Some(meta) => {
                let plan = crate::routes::assignments::DestroyPlan::plan(call, c.id, &meta, aid, Some(topic.id)).await?;
                canvas_db::assignment_versions::load_attrs(pool, aid).await?;
                Some((c, meta, plan))
            }
            None => None,
        }
    } else {
        None
    };
    // `child_topics.each(&:destroy)` includes previously deleted children.
    let children = ddb::all_child_topics(pool, topic.id).await?;
    let mut child_mids = Vec::with_capacity(children.len());
    let mut tag_ids = ddb::topic_content_tag_ids(pool, topic.id, class_name).await?;
    for child in &children {
        tag_ids.extend(ddb::topic_content_tag_ids(pool, child.id, "DiscussionTopic").await?);
        child_mids.push(canvas_db::master_courses::content_migration_id(pool, "DiscussionTopic", child.id).await?);
    }
    let tags = canvas_db::modules_rows::content_tags_by_ids(pool, &tag_ids).await?;
    let mut module_items = Vec::new();
    // `ContentTag#destroy` on a tag outside a module: its deleted save, and an
    // outcome alignment's course touch
    let mut plain_tags = Vec::new();
    for tag in &tags {
        let Some(module_id) = tag.context_module_id.filter(|_| tag.context_type == "Course") else {
            if tag.context_module_id.is_some() {
                return Err(Fallback::NOT_FOUND);
            }
            if !tag.deleted() {
                plain_tags.push(tag);
            }
            continue;
        };
        // `destroy_tag_db` resets the paced overrides the tag carried
        let course = canvas_db::modules_rows::find_course(pool, tag.context_id).await?.ok_or(Fallback::NOT_FOUND)?;
        let modules = canvas_db::modules_rows::context_modules_by_ids(pool, &[module_id]).await?;
        let cm = modules.first().ok_or(Fallback::NOT_FOUND)?;
        canvas_db::modules_rows::parse_completion_requirements(cm.completion_requirements.as_deref())
            .map_err(crate::api::raised::stored_yaml)?;
        // An unchanged save on a previously destroyed item doesn't touch its timestamp.
        if !tag.deleted() {
            module_items.push((course, module_id, tag));
        }
    }
    let topic_mid = canvas_db::master_courses::content_migration_id(pool, "DiscussionTopic", topic.id).await?;
    if crate::master_courses::is_editing_restricted(
        pool,
        topic_mid.as_deref(),
        canvas_db::master_courses::RestrictedModel::DiscussionTopic,
        canvas_db::master_courses::EditType::Any,
    )
    .await?
    {
        return Ok(TopicDestroy::Unauthorized);
    }
    // `default_values`: a group-set topic's `Time.zone.parse("Jan 1 2000")`
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let jan_2000 = chrono::NaiveDate::from_ymd_opt(2000, 1, 1).and_then(|d| d.and_hms_opt(0, 0, 0))
        .expect("2000-01-01 is a valid date");
    let subtopics_default = zone.local_to_utc(jan_2000);
    // Announcement#set_default_title counts as a content change on the save.
    let stream_recipients = if topic.is_announcement() && topic.title.is_none()
        && topic.cloned_item_id.is_none() && !topic.effective_delayed_post_at().is_some_and(|d| d > now)
    {
        let row = canvas_db::graphql_discussions::find_topic(pool, topic.id).await?.ok_or(Fallback::NOT_FOUND)?;
        super::topic_stream::participants_with_visibility(pool, ctx, &row, now).await?
    } else {
        Vec::new()
    };
    for (course, module_id, tag) in module_items {
        crate::routes::modules::destroy_tag_db(call, &course, module_id, tag, Some(me), now)
            .await.map_err(Fallback::after_write)?;
    }
    for tag in plain_tags {
        let mut conn = pool.acquire().await.map_err(Fallback::after_write)?;
        canvas_db::modules_rows::soft_delete_content_tag(&mut conn, tag.id, now).await.map_err(Fallback::after_write)?;
        drop(conn);
        if tag.tag_type.as_deref() == Some("learning_outcome") && tag.context_type == "Course" {
            canvas_db::assignments_store::touch_course(pool, tag.context_id, now).await.map_err(Fallback::after_write)?;
        }
    }
    if !stream_recipients.is_empty() {
        super::topic_stream::upsert_topic_stream_item(pool, ctx, topic.id, &stream_recipients, now)
            .await.map_err(Fallback::after_write)?;
    }
    // the announcement's `respect_context_lock_rules` on the save
    let mut changed_cols = vec!["workflow_state"];
    if topic.is_announcement() {
        let lock = match ctx {
            ResolvedContext::Course(c) => !topic.locked && course_locks_all_announcements(pool, c.id).await?,
            ResolvedContext::Group(_) => false,
        };
        if lock {
            changed_cols.push("locked");
            ddb::lock_topic(pool, topic.id).await?;
        }
    }

    let (deleted, subtopics_refreshed_at) =
        soft_delete_topic_saves(call, &topic, ctx.context_type(), ctx.id(), class_name, &stream_recipients, subtopics_default).await?;
    crate::master_courses::mark_downstream_if_child(
        pool,
        "DiscussionTopic",
        topic.id,
        topic_mid.as_deref(),
        canvas_db::master_courses::RestrictedModel::DiscussionTopic,
        &changed_cols,
        true,
        now,
    )
    .await?;
    if let Some((course, meta, plan)) = assignment {
        // loaded through `topic.assignment`: no attribute leads the version
        plan.apply(call, course, &meta, meta.id, Some(&[]), true, now).await?;
    }
    for (child, mid) in children.iter().zip(child_mids) {
        soft_delete_topic_saves(call, child, &child.context_type, child.context_id, "DiscussionTopic", &[], subtopics_default)
            .await
            .map_err(Fallback::after_write)?;
        if child.workflow_state != "deleted" {
            crate::master_courses::mark_downstream_if_child(
                pool, "DiscussionTopic", child.id, mid.as_deref(),
                canvas_db::master_courses::RestrictedModel::DiscussionTopic,
                &["workflow_state"], true, now,
            ).await?;
        }
    }

    let user_name = match deleted.user_id {
        Some(uid) => ddb::user_name_by_id(pool, uid).await?,
        None => None,
    };

    Ok(TopicDestroy::Deleted {
        json: topic_raw_as_json(&deleted, user_name, topic_mid, subtopics_refreshed_at),
        is_announcement: deleted.is_announcement(),
        title: deleted.title.clone(),
    })
}

/// The deleted save of `DiscussionTopic#destroy` for one topic: the row and its
/// callbacks, `sync_attachment_with_publish_state` (a deleted topic isn't
/// unpublished, so only its dates lock the file), and the stream items.
async fn soft_delete_topic_saves(
    call: &Call,
    topic: &TopicRow,
    context_type: &str,
    context_id: i64,
    class_name: &str,
    regenerated: &[i64],
    subtopics_default: chrono::NaiveDateTime,
) -> Result<(TopicRow, Option<chrono::NaiveDateTime>), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let subtopics_refreshed_at = ddb::default_subtopics_refreshed_at(pool, topic.id, subtopics_default).await?;
    let deleted = ddb::soft_delete_topic_after_stream_update(
        pool, topic.id, context_type, context_id, class_name, call.ctx.app.test_mode, regenerated, now,
    ).await?;
    if let Some(att_id) = topic.attachment_id {
        let locked = topic.delayed_post_at.is_some_and(|d| d > now) || topic.lock_at.is_some_and(|d| d < now);
        ddb::sync_attachment_publish_state(pool, att_id, locked, now).await?;
    }
    if !call.ctx.app.test_mode {
        enqueue_stream_items_delete(pool, topic.id, now).await?;
    }
    Ok((deleted, subtopics_refreshed_at))
}

/// `Course#lock_all_announcements?`: the inherited setting, or an elementary
/// homeroom course.
pub(crate) async fn course_locks_all_announcements(
    pool: &canvas_db::PgPool,
    course_id: i64,
) -> Result<bool, Fallback> {
    let Some((settings, account_id, homeroom)) = ddb::course_announcement_lock_facts(pool, course_id).await? else {
        return Ok(false);
    };
    let chain = canvas_db::page_env_store::account_chain_settings(pool, account_id).await?;
    use crate::page::env_helpers::{account_inherited_bool, course_inherited_bool};
    Ok(course_inherited_bool(settings.as_deref(), &chain, "lock_all_announcements", false)
        || (homeroom && account_inherited_bool(&chain, "enable_as_k5_account", false)))
}

/// `SendToStream#clear_stream_items`: `delay_if_production` runs it inline in test mode.
pub(crate) async fn clear_topic_stream_items(
    call: &Call,
    pool: &canvas_db::PgPool,
    topic_id: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    if call.ctx.app.test_mode {
        ddb::delete_topic_stream_items(pool, topic_id).await?;
        Ok(())
    } else {
        enqueue_stream_items_delete(pool, topic_id, now).await
    }
}

/// Enqueues `StreamItem.delete_all_for(["DiscussionTopic", id], ["DiscussionTopic", id])`, so
/// Ruby workers delete the items and invalidate `StreamItemCache` in Redis.
async fn enqueue_stream_items_delete(
    pool: &canvas_db::PgPool,
    topic_id: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    let pair = canvas_jobs::ruby::RubyValue::Array(vec![
        canvas_jobs::ruby::RubyValue::Str("DiscussionTopic".into()),
        canvas_jobs::ruby::RubyValue::Int(topic_id),
    ]);
    let job = canvas_jobs::ruby::RubyJob::PerformableMethod(
        canvas_jobs::ruby::PerformableMethod::on_class("StreamItem", "delete_all_for")
            .args(vec![pair.clone(), pair]),
    );
    let default_shard_id = canvas_db::default_shard_id(pool).await?;
    let opts = canvas_jobs::ruby::RubyOptions {
        shard_id: canvas_jobs::ruby::shard_id_from_default(default_shard_id),
        ..canvas_jobs::ruby::RubyOptions::default()
    };
    let mut conn = pool.acquire().await?;
    canvas_jobs::ruby::enqueue(&mut conn, &job, &opts, now)
        .await
        .map_err(Fallback::after_write)?;
    Ok(())
}

/// `DiscussionTopicsApiController#duplicate` (`POST /api/v1/{courses,groups}/:id/discussion_topics/:topic_id/duplicate`).
pub(crate) async fn duplicate(
    call: Call,
    ctx_param: ContextParam,
    topic_raw: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = check_prereqs(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let ctx = match resolve_context(&call, &ctx_param).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let topic_id = parse_local_id(&topic_raw)?;
    let pool = call.ctx.app.db.default_pool();

    let base_scope = context_base_scope(&ctx, Some(me));
    let mut bperm = DiscPerm::load(
        &call,
        &base_scope,
        &CourseworkScope::default(),
        &FilesScope::default(),
    )
    .await?;
    if !bperm
        .ask(|p| context_can(p, &ctx, Some(UserId(me)), "read"))
        .await?
    {
        return Ok(unauthorized(&call));
    }

    let Some(topic) = ddb::find_topic(pool, ctx.context_type(), ctx.id(), topic_id, true).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let cw = CourseworkScope {
        discussion_topics: vec![topic.id],
        assignments: topic.assignment_id.into_iter().collect(),
        ..CourseworkScope::default()
    };
    let mut perm = DiscPerm::load(&call, &base_scope, &cw, &FilesScope::default()).await?;
    let (can_read, can_dup, can_moderate) = perm
        .ask(|p| {
            let dt = &p.facts.coursework.discussion_topics[&topic.id];
            (
                p.grants(dt, Some(UserId(me)), "read"),
                p.grants(dt, Some(UserId(me)), "duplicate"),
                context_can(p, &ctx, Some(UserId(me)), "moderate_forum"),
            )
        })
        .await?;
    if !can_read {
        return Ok(unauthorized(&call));
    }
    if topic.is_announcement() {
        return Ok(call.enc.render(
            StatusCode::BAD_REQUEST,
            json!({ "error": "announcements cannot be duplicated" }),
        ));
    }
    if !can_dup {
        return Ok(unauthorized(&call));
    }

    // `assignment.duplicate(duplicate_discussion_topic: false, discussion_topic_for_checkpoints:)`
    // for an unpublished copy of a course topic; its checkpoints are recreated by the
    // creator service. Planned before any write.
    let mut checkpoints = Vec::new();
    let mut graded_course = None;
    if let Some(aid) = topic.assignment_id {
        let course_id = super::module_action::context_course_id(&ctx).ok_or(Fallback::NOT_FOUND)?;
        let course = canvas_db::modules_rows::find_course(pool, course_id).await?.ok_or(Fallback::NOT_FOUND)?;
        if super::entries::checkpoints_enabled(&call, course.account_id).await? {
            checkpoints = canvas_db::modules_rows::discussion_checkpoints_to_copy(pool, aid).await?.unwrap_or_default();
            if !checkpoints.is_empty() {
                crate::routes::assignments::checkpoints::check_checkpoints_supported(pool, course_id).await?;
            }
        }
        let position = canvas_db::discussions_dup_rows::assignment_list_position(pool, aid).await?
            .ok_or_else(|| Fallback::nil_method("+"))?;
        let horizon = crate::file_store::horizon_course(&call, course_id).await?;
        graded_course = Some((aid, course, position, horizon));
    }

    let now = call.ctx.clock.now_naive();
    // People who can't moderate get the copy published (`new_topic.publish`)
    let (workflow_state, last_reply_at) = if can_moderate {
        ("unpublished", None)
    } else if topic.delayed_post_at.is_some_and(|d| d > now) {
        ("post_delayed", Some(now))
    } else {
        ("active", Some(now))
    };
    let stream_recips = if workflow_state == "active" {
        let sids = if topic.is_section_specific {
            Some(ddb::topic_section_visibility_ids(pool, topic.id).await?)
        } else {
            None
        };
        match &ctx {
            ResolvedContext::Course(c) if topic.lock_at.is_some_and(|l| l < now) => {
                Some(canvas_db::assignments_submittable::course_participating_admin_ids(pool, c.id).await?)
            }
            _ => Some(super::topic_stream::topic_active_participants(pool, &ctx, me, sids.as_deref(), now).await?),
        }
    } else {
        None
    };
    let broadcast = if workflow_state == "active" && super::topic_stream::topic_notifications_exist(pool).await? {
        match &ctx {
            ResolvedContext::Course(c) if !canvas_db::notify_store::course_available(pool, c.id).await? => None,
            ResolvedContext::Course(c) => {
                let sids = if topic.is_section_specific {
                    Some(ddb::topic_section_visibility_ids(pool, topic.id).await?)
                } else {
                    None
                };
                let scope = crate::notifications::TopicScope {
                    sections: sids.as_deref(),
                    admins_only: topic.lock_at.is_some_and(|l| l < now),
                };
                crate::notifications::plan_new_topic(pool, c.id, c.root_account_id, Some(me), topic.message.as_deref(), scope).await?
            }
            ResolvedContext::Group(g) if g.context_type == "Course"
                && canvas_db::notify_store::course_available(pool, g.context_id).await? =>
            {
                crate::notifications::plan_new_group_topic(
                    pool, g.id, g.context_id, g.root_account_id, Some(me), topic.message.as_deref(),
                ).await?
            }
            ResolvedContext::Group(_) => None,
        }
    } else {
        None
    };
    let initial_pos = if topic.pinned {
        Some(ddb::max_any_topic_position(pool, ctx.context_type(), ctx.id()).await? + 1)
    } else {
        None
    };
    // `create_participant` runs before the children exist, so a group-set root holds the
    // author's subscription (`:not_in_group_set`), as does a group the author isn't in.
    let hold = topic.group_category_id.is_some()
        || (topic.require_initial_post && !can_moderate)
        || match &ctx {
            ResolvedContext::Group(g) => !ddb::group_has_member(pool, g.id, me).await?,
            ResolvedContext::Course(_) => false,
        };
    let new_id =
        duplicate_topic_rows(pool, &ctx, &topic, me, workflow_state, initial_pos, last_reply_at, hold, None, now).await?;
    // the copy's assignment, saved with the topic
    let mut new_assignment = None;
    if let Some((aid, course, _, horizon)) = &graded_course {
        let title = canvas_db::modules_rows::topic_title(pool, new_id).await?.unwrap_or_default();
        let new_aid = canvas_db::assignments_store::insert_duplicate_assignment(pool, *aid, &title, now).await?;
        canvas_db::outcomes_rubrics_writes::duplicate_assignment_rubric(pool, *aid, new_aid, now).await?;
        canvas_db::assignments_store::touch_assignment_group_of(pool, new_aid, now).await?;
        if *horizon {
            canvas_db::modules_rows::copy_estimated_duration(pool, "assignment_id", *aid, new_aid, course.root_account_id, now).await?;
        }
        canvas_db::assignments_store::create_default_post_policy(pool, course.id, new_aid, course.root_account_id, now).await?;
        canvas_db::modules_rows::link_topic_assignment(pool, new_id, new_aid).await?;
        if topic.group_category_id.is_some() {
            let children = plan_subtopics(pool, new_id, None, None).await?;
            ddb::refresh_subtopics(pool, new_id, &children, now).await.map_err(Fallback::after_write)?;
        }
        if !checkpoints.is_empty() {
            crate::routes::modules::duplicate_content::copy_checkpoints(
                &call, course, *aid, new_aid, new_id, topic.reply_to_entry_required_count, &checkpoints, now,
            )
            .await
            .map_err(crate::api::Fallback::after_write)?;
        }
        new_assignment = Some(new_aid);
    }
    schedule_copy_delayed_post(pool, &topic, new_id, now).await?;
    if let Some(recips) = &stream_recips {
        let zone = crate::time_parse::request_zone(&call.ctx).await.map_err(Fallback::after_write)?;
        let times = crate::routes::graphql::StreamTimes::Fresh(&zone);
        super::topic_stream::upsert_topic_stream_item_as(pool, &ctx, new_id, recips, now, times, None)
            .await
            .map_err(crate::api::Fallback::after_write)?;
    }

    if let Some(b) = broadcast {
        let saved = ddb::find_topic(pool, ctx.context_type(), ctx.id(), new_id, false).await?
            .ok_or(Fallback::AFTER_WRITE)?;
        b.send(pool, &crate::notifications::base_url(&call.ctx), new_id,
            saved.title.as_deref().unwrap_or_default(), saved.message.as_deref(), now)
            .await.map_err(Fallback::after_write)?;
    }

    let is_course = matches!(ctx, ResolvedContext::Course(_));
    let targs = TopicArgs {
        context: Some(ctx.kind()),
        include_assignment: true,
        override_dates: true,
        include_sections: true,
        batch_mode: false,
        ..TopicArgs::default()
    };
    let mut drows = DiscussionRows::load(
        pool,
        &DiscussionNeed {
            course: match ctx.kind() {
                ContextKind::Course(id) => Some(id),
                _ => None,
            },
            group: match ctx.kind() {
                ContextKind::Group(id) => Some(id),
                _ => None,
            },
            topics: vec![new_id],
            viewer: Some(me),
            include_assignment: true,
            include_sections: is_course,
            batch_mode: false,
            include_context_enrollment_feed_code: true,
            ..DiscussionNeed::default()
        },
        call.ctx.domain_root_account.id,
        now,
    )
    .await?;
    crate::user_content::prerender_discussions(&call, &mut drows, Some(me)).await;
    let (gs, cw, fs) = drows.policy_scopes(Some(me), call.ctx.domain_root_account.id);
    let mut rperm = DiscPerm::load(&call, &gs, &cw, &fs).await.map_err(Fallback::after_write)?;
    let enc_key = encryption_key(&call)?;
    // after the copy is saved: answer Rails' 500 rather than proxy
    let jwt_key = jwt_encryption_key().map_err(Fallback::after_write)?;
    let mut obj = rperm
        .ask(|p| -> Result<Map<String, Value>, Fallback> {
            let v = view(&call, p, &drows.base);
            let dv = DiscussionView {
                view: &v,
                rows: &drows,
                encryption_key: enc_key,
                jwt_key,
            };
            Ok(dv.discussion_topic_api_json(new_id, &targs)?)
        })
        .await??;

    if topic.pinned {
        let target_pos = topic.position.unwrap_or(0) + 1;
        ddb::insert_topic_at_position(pool, ctx.context_type(), ctx.id(), new_id, target_pos, now)
            .await?;
        let positions = ddb::pinned_topic_positions(pool, ctx.context_type(), ctx.id()).await?;
        let mut pos_map = Map::new();
        for (tid, pos) in positions {
            pos_map.insert(tid.to_string(), json!(pos));
        }
        obj.insert("new_positions".into(), Value::Object(pos_map));
    }
    // `new_topic.assignment.insert_at(@topic.assignment.position + 1)`, then a
    // version for that save
    if let (Some(new_aid), Some((_, _, position, _))) = (new_assignment, &graded_course) {
        let target = *position + 1;
        if canvas_db::discussions_dup_rows::assignment_insert_at(pool, new_aid, target, now).await? {
            let mut attrs = canvas_db::assignment_versions::load_attrs(pool, new_aid)
                .await
                .map_err(crate::api::Fallback::after_write)?;
            let zone = crate::time_parse::request_zone(&call.ctx).await.map_err(Fallback::after_write)?;
            if !zone.is_utc() {
                attrs.in_zone(&zone.iana, |t| zone.utc_to_local(t));
            }
            let mut tx = pool.begin().await?;
            canvas_db::assignment_versions::insert_version(&mut tx, new_aid, &attrs.version_yaml(&[]), now).await?;
            tx.commit().await?;
        }
        obj.insert("set_assignment".into(), json!(true));
    }

    Ok(call.json(Value::Object(obj)))
}


/// The copy's `schedule_delayed_transitions` on its first save (a new
/// record's `delayed_post_at` counts as changed). A graded copy saves after
/// its assignment, so callers run this once the assignment's rows are written.
pub(crate) async fn schedule_copy_delayed_post(
    pool: &canvas_db::PgPool,
    topic: &TopicRow,
    new_id: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    match topic.delayed_post_at {
        Some(run_at) => enqueue_delayed_post_job(pool, new_id, topic.is_announcement(), run_at, now).await,
        None => Ok(()),
    }
}

/// `DiscussionTopic#duplicate` and its `save!` for a topic without an
/// assignment: the copy (`copy_title` from `get_copy_title`), the author's
/// participant (subscription held when `hold`), and a group set's children.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn duplicate_topic_rows(
    pool: &canvas_db::PgPool,
    ctx: &ResolvedContext,
    topic: &TopicRow,
    me: i64,
    workflow_state: &str,
    initial_pos: Option<i32>,
    last_reply_at: Option<chrono::NaiveDateTime>,
    hold: bool,
    title: Option<String>,
    now: chrono::NaiveDateTime,
) -> Result<i64, Fallback> {
    let copy_title = match title {
        Some(title) => title,
        None => compute_copy_title(pool, ctx.context_type(), ctx.id(), topic.title.as_deref().unwrap_or("")).await?,
    };
    let new_id = ddb::duplicate_discussion_topic(
        pool,
        topic,
        &copy_title,
        me,
        workflow_state,
        initial_pos,
        last_reply_at,
        now,
    )
    .await?;
    if hold {
        ddb::set_author_participant_subscribed(pool, new_id, me, false).await?;
    }
    if topic.group_category_id.is_some() {
        let plan = plan_subtopics(pool, new_id, None, None).await?;
        ddb::refresh_subtopics(pool, new_id, &plan, now)
            .await
            .map_err(crate::api::Fallback::after_write)?;
    }
    Ok(new_id)
}

async fn parse_and_validate_specific_sections(
    call: &Call,
    pool: &canvas_db::PgPool,
    ctx: &ResolvedContext,
    me: i64,
    errors: &mut Map<String, Value>,
) -> Result<(bool, Vec<i64>), Fallback> {
    if !call.params.has("specific_sections") {
        return Ok((false, vec![]));
    }
    if call.params.get("specific_sections") == Some("all") {
        return Ok((false, vec![]));
    }
    let mut raw_ids: Vec<String> = Vec::new();
    let arr = call.params.array("specific_sections");
    if !arr.is_empty() {
        for v in arr {
            for part in v.split(',') {
                let p = part.trim();
                if !p.is_empty() {
                    raw_ids.push(p.to_string());
                }
            }
        }
    } else if let Some(s) = call.params.get("specific_sections") {
        for part in s.split(',') {
            let p = part.trim();
            if !p.is_empty() {
                raw_ids.push(p.to_string());
            }
        }
    }
    let mut parsed: Vec<i64> = Vec::with_capacity(raw_ids.len());
    for raw in &raw_ids {
        let sid = crate::api::find::find_id(raw)?.ok_or(Fallback::NOT_FOUND)?;
        parsed.push(sid);
    }
    parsed.sort_unstable();
    parsed.dedup();

    if canvas_db::graphql_wave10::existing_course_section_ids(pool, &parsed).await?.len() != parsed.len() {
        return Err(Fallback::NOT_FOUND);
    }
    verify_section_visibility(pool, ctx, me, &parsed, errors).await?;
    Ok((true, parsed))
}

async fn verify_section_visibility(
    pool: &canvas_db::PgPool,
    ctx: &ResolvedContext,
    me: i64,
    parsed: &[i64],
    errors: &mut Map<String, Value>,
) -> Result<(), Fallback> {
    let ResolvedContext::Course(c) = ctx else { return Ok(()) };
    let active_in_course = ddb::course_active_section_ids(pool, c.id, parsed).await?;
    let invalid: Vec<i64> = match ddb::course_visible_section_ids(pool, c.id, me).await? {
        None => vec![],
        Some(vis) => active_in_course
            .into_iter()
            .filter(|sid| !vis.contains(sid))
            .collect(),
    };
    if !invalid.is_empty() {
        let list = invalid
            .iter()
            .map(|id| id.to_string())
            .collect::<Vec<_>>()
            .join(", ");
        errors.insert(
            "specific_sections".into(),
            json!(format!(
                "You do not have permissions to modify discussion for section(s) {list}"
            )),
        );
    }

    Ok(())
}

/// ActiveRecord validations on the topic and its section visibilities.
async fn validate_topic_context(
    call: &Call,
    ctx: &ResolvedContext,
    announcement: bool,
    sections: Option<&[i64]>,
    grouped: bool,
    errors: &mut Map<String, Value>,
) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    if let ResolvedContext::Course(c) = ctx {
        if !announcement
            && canvas_db::discussions_anon::course_horizon_column(pool, c.id).await?
            && crate::routes::groups_collab::feature_enabled(
                call,
                canvas_db::feature_flags::ContextRef::Account(c.account_id),
                "horizon_course_setting",
            ).await?
        {
            let message = "Discussions are not supported";
            errors.insert("discussion_type".into(), json!([{
                "attribute": "discussion_type", "message": message, "type": message,
            }]));
        }
    }
    let Some(sections) = sections else { return Ok(()) };
    let mut messages = Vec::new();
    if sections.is_empty() {
        messages.push("Section specific topics must have sections");
    }
    if matches!(ctx, ResolvedContext::Group(_)) {
        messages.push("Only course announcements and discussions can be section-specific");
    }
    if grouped {
        messages.push("Discussions with groups cannot be section-specific");
    }
    // DiscussionTopicSectionVisibility checks the two numeric context ids.
    let valid = ddb::course_section_ids_in_course(pool, ctx.id(), sections).await?;
    if valid.len() < sections.len() {
        let field = "discussion_topic_section_visibilities";
        let error = json!({ "attribute": field, "message": "is invalid", "type": "invalid" });
        errors.insert(field.into(), Value::Array(vec![error; 2 * (sections.len() - valid.len())]));
    }
    if !messages.is_empty() {
        let field = "is_section_specific";
        errors.insert(field.into(), Value::Array(messages.into_iter()
            .map(|m| json!({ "attribute": field, "message": m, "type": m }))
            .collect()));
    }
    Ok(())
}

// Rails rolls back the save if the reference topic isn't in this context.
async fn position_after(
    call: &Call,
    pool: &canvas_db::PgPool,
    ctx: &ResolvedContext,
    can_moderate: bool,
) -> Result<Option<i32>, Fallback> {
    let Some(raw) = call.params.get("position_after").filter(|_| can_moderate) else {
        return Ok(None);
    };
    let id = parse_local_id(raw)?;
    let position = ddb::find_active_topic_position(pool, ctx.context_type(), ctx.id(), id)
        .await?.ok_or(Fallback::NOT_FOUND)?;
    Ok(Some(position.unwrap_or(1)))
}

async fn apply_positioning_params(
    call: &Call,
    pool: &canvas_db::PgPool,
    ctx: &ResolvedContext,
    after_position: Option<i32>,
    topic_id: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    if let Some(target) = after_position {
        ddb::insert_topic_at_position(pool, ctx.context_type(), ctx.id(), topic_id, target, now)
            .await?;
    }
    if let Some(at_raw) = call.params.get("position_at").filter(|s| !s.is_empty()) {
        let target: i32 = at_raw.parse().unwrap_or(0);
        ddb::insert_topic_at_position(pool, ctx.context_type(), ctx.id(), topic_id, target, now)
            .await?;
    }
    Ok(())
}

/// `DuplicatingObjects#get_copy_title(topic, "Copy", title)`.
async fn compute_copy_title(
    pool: &canvas_db::PgPool,
    context_type: &str,
    context_id: i64,
    entity_title: &str,
) -> Result<String, Fallback> {
    let normalize = |s: &str| s.replace(' ', "-").to_lowercase();
    let copy_suffix = "Copy";
    let norm_title = normalize(entity_title);
    let norm_suffix = "copy";

    let (is_multiple_copy, possible_num) = if let Some(idx) = norm_title.rfind("copy-") {
        let after = &norm_title[idx + 5..];
        if after.bytes().all(|b| b.is_ascii_digit()) {
            let num = if after.is_empty() {
                None
            } else {
                after.parse::<u64>().ok()
            };
            (true, num)
        } else {
            (false, None)
        }
    } else {
        (false, None)
    };

    let (potential_title, mut num_to_try) = if norm_title.ends_with(norm_suffix) || is_multiple_copy {
        let next = possible_num.map(|n| n + 1).unwrap_or(2);
        (entity_title.to_string(), next)
    } else {
        (format!("{entity_title} {copy_suffix}"), 2)
    };

    let title_base = if is_multiple_copy {
        potential_title
            .trim_end_matches(|c: char| c.is_ascii_digit())
            .to_string()
    } else {
        format!("{potential_title} ")
    };
    let search_term = if title_base.is_empty() {
        String::new()
    } else {
        let mut chars = title_base.chars();
        chars.next_back();
        chars.as_str().to_string()
    };

    let existing: std::collections::HashSet<String> =
        ddb::topic_titles_starting_with(pool, context_type, context_id, &search_term)
            .await?
            .into_iter()
            .map(|t| normalize(&t))
            .collect();

    if !existing.contains(&normalize(&potential_title)) {
        return Ok(potential_title);
    }
    loop {
        let attempt = format!("{title_base}{num_to_try}");
        num_to_try += 1;
        if !existing.contains(&normalize(&attempt)) {
            return Ok(attempt);
        }
    }
}

/// `DiscussionTopicsController#reorder` (`POST /api/v1/{courses,groups}/:id/discussion_topics/reorder`).
pub(crate) async fn reorder(
    call: Call,
    ctx_param: ContextParam,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = check_prereqs(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let ctx = match resolve_context(&call, &ctx_param).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let gscope = context_base_scope(&ctx, Some(me));
    let mut perm = DiscPerm::load(
        &call,
        &gscope,
        &CourseworkScope::default(),
        &FilesScope::default(),
    )
    .await?;
    let (ctx_read, can_update) = perm
        .ask(|p| {
            let u = Some(UserId(me));
            let cr = context_can(p, &ctx, u, "read");
            let cu = context_can(p, &ctx, u, "read_forum")
                && context_can(p, &ctx, u, "moderate_forum");
            (cr, cu)
        })
        .await?;
    if !ctx_read || !can_update {
        return Ok(unauthorized(&call));
    }

    let raw_list = if !call.params.list("order").is_empty() {
        call.params
            .list("order")
            .into_iter()
            .map(str::to_string)
            .collect::<Vec<_>>()
    } else if let Some(s) = call.params.get("order") {
        s.split(',')
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty())
            .collect()
    } else {
        vec![]
    };
    if raw_list.is_empty() {
        return Ok(call.enc.render(
            StatusCode::BAD_REQUEST,
            json!({ "errors": [{ "message": "order parameter required" }] }),
        ));
    }
    let mut order_ids = Vec::with_capacity(raw_list.len());
    for raw in &raw_list {
        order_ids.push(parse_local_id(raw)?);
    }

    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let Some(new_order) =
        ddb::reorder_pinned_topics(pool, ctx.context_type(), ctx.id(), &order_ids, now).await?
    else {
        return Ok(call.enc.render(
            StatusCode::BAD_REQUEST,
            json!({ "errors": [{ "message": "topics not found" }] }),
        ));
    };

    let order_strs: Vec<Value> = new_order.into_iter().map(|id| Value::String(id.to_string())).collect();
    Ok(call.json(json!({ "reorder": true, "order": order_strs })))
}

/// Matches `@topic.as_json(include: { user: { only: :name } })` returned by `destroy`.
fn topic_raw_as_json(
    t: &TopicRow,
    user_name: Option<String>,
    migration_id: Option<String>,
    subtopics_refreshed_at: Option<chrono::NaiveDateTime>,
) -> Value {
    use canvas_serializers::time;
    let opt_s = |o: Option<String>| o.map_or(Value::Null, Value::String);
    let opt_i = |o: Option<i64>| o.map_or(Value::Null, Value::from);
    let opt_i32 = |o: Option<i32>| o.map_or(Value::Null, Value::from);
    let mut m = Map::new();
    m.insert("id".into(), t.id.into());
    m.insert("title".into(), opt_s(t.title.clone()));
    m.insert("message".into(), opt_s(t.message.clone()));
    m.insert("context_id".into(), t.context_id.into());
    m.insert("context_type".into(), t.context_type.clone().into());
    m.insert("user_id".into(), opt_i(t.user_id));
    m.insert("workflow_state".into(), t.workflow_state.clone().into());
    m.insert("last_reply_at".into(), time(t.last_reply_at));
    m.insert("created_at".into(), time(Some(t.created_at)));
    m.insert("updated_at".into(), time(Some(t.updated_at)));
    m.insert("delayed_post_at".into(), time(t.delayed_post_at));
    m.insert("posted_at".into(), time(t.posted_at));
    m.insert("assignment_id".into(), opt_i(t.assignment_id));
    m.insert("attachment_id".into(), opt_i(t.attachment_id));
    m.insert("deleted_at".into(), time(t.deleted_at));
    m.insert("root_topic_id".into(), opt_i(t.root_topic_id));
    m.insert("could_be_locked".into(), t.could_be_locked.into());
    m.insert("cloned_item_id".into(), opt_i(t.cloned_item_id));
    m.insert("context_code".into(), opt_s(t.context_code.clone()));
    m.insert("position".into(), opt_i32(t.position));
    m.insert("migration_id".into(), opt_s(migration_id));
    m.insert("old_assignment_id".into(), opt_i(t.assignment_id));
    m.insert("subtopics_refreshed_at".into(), time(subtopics_refreshed_at));
    m.insert("last_assignment_id".into(), Value::Null);
    m.insert("external_feed_id".into(), opt_i(t.external_feed_id));
    m.insert("editor_id".into(), opt_i(t.editor_id));
    m.insert("podcast_enabled".into(), t.podcast_enabled.into());
    m.insert("podcast_has_student_posts".into(), t.podcast_has_student_posts.into());
    m.insert("require_initial_post".into(), t.require_initial_post.into());
    m.insert("discussion_type".into(), opt_s(t.discussion_type.clone()));
    m.insert("lock_at".into(), time(t.lock_at));
    m.insert("pinned".into(), t.pinned.into());
    m.insert("locked".into(), t.locked.into());
    m.insert("group_category_id".into(), opt_i(t.group_category_id));
    m.insert("allow_rating".into(), t.allow_rating.into());
    m.insert("only_graders_can_rate".into(), t.only_graders_can_rate.into());
    m.insert("sort_by_rating".into(), t.sort_by_rating.into());
    m.insert("todo_date".into(), time(t.todo_date));
    m.insert("is_section_specific".into(), t.is_section_specific.into());
    m.insert("root_account_id".into(), t.root_account_id.into());
    m.insert("anonymous_state".into(), opt_s(t.anonymous_state.clone()));
    m.insert("is_anonymous_author".into(), t.is_anonymous_author.into());
    m.insert(
        "reply_to_entry_required_count".into(),
        t.reply_to_entry_required_count.into(),
    );
    m.insert("unlock_at".into(), time(t.unlock_at));
    m.insert("only_visible_to_overrides".into(), t.only_visible_to_overrides.into());
    m.insert("summary_enabled".into(), t.summary_enabled.into());
    m.insert("edited_at".into(), time(t.edited_at));
    m.insert("sort_order".into(), t.sort_order.clone().into());
    m.insert("sort_order_locked".into(), t.sort_order_locked.into());
    m.insert("expanded".into(), t.expanded.into());
    m.insert("expanded_locked".into(), t.expanded_locked.into());
    m.insert("ordered_pinned_posts".into(), Value::Array(vec![]));
    if let Some(name) = user_name {
        m.insert("user".into(), json!({ "user": { "name": name } }));
    }
    let mut outer = Map::new();
    outer.insert("discussion_topic".into(), Value::Object(m));
    let _ = HashMap::<i64, i64>::new;
    Value::Object(outer)
}

fn assignment_requested(params: &indexmap::IndexMap<String, api::Param>) -> bool {
    params.get("set_assignment").is_none_or(|v| {
        v.text().is_some_and(|t| matches!(t.to_ascii_lowercase().as_str(), "yes" | "y" | "true" | "t" | "on" | "1"))
    })
}

/// `apply_assignment_parameters` for a graded topic's existing assignment: the
/// submittable's `name`/`published` and the `group_category_id` reset go into the
/// params, then `update_api_assignment` runs through the assignments core in topic
/// mode (its sync save and versions), with the topic's message as the description.
#[allow(clippy::too_many_arguments)]
async fn run_graded_topic_update(
    call: &Call,
    course_id: i64,
    asg_id: i64,
    topic_id: i64,
    ap: &indexmap::IndexMap<String, crate::api::Param>,
    title: &str,
    published: bool,
    message: Option<&str>,
) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let mut a: Map<String, Value> = ap.iter().map(|(k, v)| (k.clone(), v.to_json())).collect();
    if !ddb::assignment_has_submitted_submissions(pool, asg_id).await? {
        a.insert("group_category_id".into(), Value::Null);
    }
    a.insert("published".into(), Value::Bool(published));
    a.insert("name".into(), Value::String(title.to_string()));
    a.remove("anonymous_peer_reviews");
    let mut body = Map::new();
    body.insert("assignment".into(), Value::Object(a));
    let inner = Call {
        ctx: call.ctx.clone(),
        params: crate::api::params::Params::from_query("").with_json(body),
        enc: crate::api::json::Encoding::default(),
        origin: call.origin.clone(),
    };
    // SubmittableHelper ignores the return value of update_api_assignment.
    // On validation errors the sync save still stands, without the invalid fields.
    let res = crate::routes::assignments::update_for_rest_topic(
        inner, course_id, asg_id, topic_id, message.map(str::to_string),
    ).await?;
    if res.status() == StatusCode::BAD_REQUEST {
        let now = call.ctx.clock.now_naive();
        canvas_db::assignments_store::touch_assignment_group_of(pool, asg_id, now).await?;
        canvas_db::assignments_store::touch_course(pool, course_id, now).await?;
    }
    Ok(())
}

/// `apply_assignment_parameters` building a topic's first assignment, as Rails does:
/// `@context.assignments.build` saved by the topic's sync save (title, `discussion_topic`,
/// published state, the message as description), which is the core's topic-mode
/// create with only those attributes; then the topic points at it; then
/// `update_api_assignment` with the request's params. If that last step can't be
/// served, remove the bare assignment and report the failed save.
#[allow(clippy::too_many_arguments)]
async fn run_graded_topic_create(
    call: &Call,
    course_id: i64,
    topic_id: Option<i64>,
    ap: &indexmap::IndexMap<String, crate::api::Param>,
    title: &str,
    published: bool,
    message: Option<&str>,
    now: chrono::NaiveDateTime,
) -> Result<i64, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    if let Some(tid) = topic_id {
        if let Some(id) = ddb::restore_topic_assignment(pool, tid, now).await? {
            // The restore publishes the old assignment before applying the
            // new points. SimplyVersioned sees both saves independently.
            let attrs = canvas_db::assignment_versions::load_attrs(pool, id).await.map_err(Fallback::after_write)?;
            let yaml = attrs.version_yaml(&["workflow_state", "context_type", "title", "points_possible"]);
            canvas_db::assignment_versions::insert_version_now(pool, id, &yaml, now).await?;
            crate::routes::assignments::refresh_participation_counts(pool, course_id, 1, now)
                .await.map_err(Fallback::after_write)?;
            ddb::link_topic_assignment(pool, tid, id, now).await?;
            run_graded_topic_update(call, course_id, id, tid, ap, title, published, message)
                .await.map_err(Fallback::after_write)?;
            return Ok(id);
        }
    }
    // write-safety-reset: the restore returns above. A missing old assignment changed no rows.
    let bare = json!({
        "name": title,
        "published": published,
        "submission_types": ["discussion_topic"],
    });
    let mut body = Map::new();
    body.insert("assignment".into(), bare);
    let inner = Call {
        ctx: call.ctx.clone(),
        params: crate::api::params::Params::from_query("").with_json(body),
        enc: crate::api::json::Encoding::default(),
        origin: call.origin.clone(),
    };
    let res = crate::routes::assignments::create_bare_for_rest_topic(inner, course_id, message.map(str::to_string)).await?;
    if !matches!(res.status(), StatusCode::OK | StatusCode::CREATED) {
        // write-safety: a refused bare create writes nothing. The sync save! raises RecordInvalid.
        return Err(Fallback::raised("ActiveRecord::RecordInvalid", "Validation failed".to_string()));
    }
    let bytes = axum::body::to_bytes(res.into_body(), 16 * 1024 * 1024)
        .await
        .map_err(crate::api::Fallback::after_write)?;
    let asg: Value = serde_json::from_slice(&bytes).map_err(crate::api::Fallback::after_write)?;
    let asg_id = asg.get("id").and_then(Value::as_i64).ok_or(crate::api::Fallback::AFTER_WRITE)?;
    // a new topic is inserted (and linked) by the caller once this succeeds
    if let Some(tid) = topic_id {
        ddb::link_topic_assignment(pool, tid, asg_id, now).await?;
    }
    let mut rest = ap.clone();
    rest.shift_remove("set_assignment");
    if let Err(why) = run_graded_topic_update(call, course_id, asg_id, topic_id.unwrap_or(0), &rest, title, published, message).await {
        ddb::undo_topic_assignment_create(pool, topic_id.unwrap_or(0), asg_id).await?;
        return Err(Fallback::after_write(why));
    }
    Ok(asg_id)
}

/// `publish!` after a REST create's `apply_assignment_parameters`: the topic's sync
/// publishes the new assignment in one plain save.
async fn run_graded_topic_publish(call: &Call, course_id: i64, asg_id: i64, title: &str, message: Option<&str>) -> Result<(), Fallback> {
    let mut body = Map::new();
    body.insert("assignment".into(), json!({ "name": title, "published": true }));
    let inner = Call {
        ctx: call.ctx.clone(),
        params: crate::api::params::Params::from_query("").with_json(body),
        enc: crate::api::json::Encoding::default(),
        origin: call.origin.clone(),
    };
    let res = crate::routes::assignments::publish_for_rest_topic(inner, course_id, asg_id, 0, message.map(str::to_string)).await?;
    if res.status() != StatusCode::OK {
        return Err(Fallback::AFTER_WRITE);
    }
    Ok(())
}
