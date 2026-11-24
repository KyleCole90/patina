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
    }
}

/// `DiscussionTopicsController#index` (JSON API for Course & Group).
pub(crate) async fn index(call: Call, ctx_param: ContextParam, lang: Option<String>) -> Outcome {
    if let Some(res) = check_prereqs(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    if call.params.has("root_discussion_topic_id") {
        return Err(Fallback("discussion_topics#index child_topic redirect"));
    }
    if call
        .params
        .get("search_term")
        .is_some_and(|s| !s.is_empty())
    {
        return Err(Fallback("discussion_topics#index search_term"));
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
            let skip_sec = SKIP_SECTION_PERMS
                .iter()
                .any(|r| context_can(p, &ctx, u, r));
            let cma = context_can(p, &ctx, u, "manage") || context_can(p, &ctx, u, "read_as_admin");
            (cr, rk, cm, skip_sec, cma)
        })
        .await?;

    if !ctx_read || !can_read_kind {
        return Ok(unauthorized(&call));
    }

    // Parse scope=locked,unlocked,pinned,unpinned
    let mut states: Vec<String> = Vec::new();
    if let Some(raw_scope) = call.params.get("scope") {
        if !raw_scope.is_empty() {
            states = raw_scope
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
        }
    }
    let has_state = |s: &str| states.iter().any(|x| x == s);
    if (has_state("pinned") && has_state("unpinned"))
        || (has_state("locked") && has_state("unlocked"))
    {
        return Ok(call.enc.render(
            StatusCode::BAD_REQUEST,
            json!({ "errors": { "scope": "scope is contradictory" } }),
        ));
    }
    let pinned = if has_state("pinned") {
        PinnedFilter::Pinned
    } else if has_state("unpinned") {
        PinnedFilter::Unpinned
    } else {
        PinnedFilter::Any
    };

    // Order by
    let order_by = match call.params.get("order_by") {
        Some("recent_activity") => TopicOrderBy::RecentActivity,
        Some("title") => TopicOrderBy::Title,
        _ if only_announcements => TopicOrderBy::PostedAt,
        _ => TopicOrderBy::Position,
    };

    let filter_unread_for = if call.params.get("filter_by") == Some("unread") {
        Some(me)
    } else {
        None
    };

    // Blueprint child course restrictions when `moderate_forum`
    if can_moderate {
        if let ResolvedContext::Course(c) = &ctx {
            if ddb::course_is_blueprint_child(pool, c.id).await? {
                return Err(Fallback("discussion_topics#index master_course_status"));
            }
        }
    }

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
    let pre_page = page_with_default_per_page(&call.params, usize::MAX / 4, 100)
        .ok_or(Fallback("invalid pagination"))?;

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
            limit: pre_page.per_page,
            offset: page_offset(&pre_page),
        },
    )
    .await?;

    let page = page_with_default_per_page(&call.params, total as usize, 100)
        .ok_or(Fallback("invalid pagination"))?;

    let exclude_cm_locked = call.params.boolean("exclude_context_module_locked_topics");
    let topic_ids: Vec<i64> = rows_page.iter().map(|t| t.id).collect();
    let mut out = Vec::with_capacity(topic_ids.len());

    if !topic_ids.is_empty() {
        let mut targs = topic_args_from_params(&call, ctx.kind());
        targs.user_can_moderate = Some(can_moderate);
        targs.include_root_topic_fields = true;

        let drows = DiscussionRows::load(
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

        if exclude_cm_locked && !drows.topics_with_module_tags.is_empty() {
            return Err(Fallback("exclude_context_module_locked_topics with module tags"));
        }

        let (gs, cw, fs) = drows.policy_scopes(Some(me), call.ctx.domain_root_account.id);
        let mut dperm = DiscPerm::load(&call, &gs, &cw, &fs).await?;
        let enc_key = encryption_key(&call)?;
        let jwt_key = jwt_encryption_key()?;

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
                    if has_state("locked") || has_state("unlocked") {
                        let is_locked = dv.topic_lock_info(tid, false)?.is_some();
                        if has_state("unlocked") && is_locked {
                            continue;
                        }
                        if has_state("locked") && !is_locked {
                            continue;
                        }
                    }
                    let dt = &p.facts.coursework.discussion_topics[&tid];
                    if !p.grants(dt, Some(UserId(me)), "read") {
                        continue;
                    }
                    let obj = dv.discussion_topic_api_json(tid, &targs)?;
                    res.push(Value::Object(obj));
                }
                Ok(res)
            })
            .await??;
    }

    let url = format!("{}{}/discussion_topics", call.origin, ctx.api_prefix());
    let link = page.link_header(&url, &call.params);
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
    let topic_id = parse_local_id(&topic_raw, "non-numeric topic_id")?;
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
    let drows = DiscussionRows::load(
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

    let (gs, cw, fs) = drows.policy_scopes(Some(me), call.ctx.domain_root_account.id);
    let mut perm = DiscPerm::load(&call, &gs, &cw, &fs).await?;
    let can_read = perm
        .ask(|p| {
            let dt = &p.facts.coursework.discussion_topics[&topic.id];
            p.grants(dt, Some(UserId(me)), "read")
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

    Ok(call.json(json_val))
}

/// `DiscussionTopicsController#create` (`POST /api/v1/{courses,groups}/:id/discussion_topics`).
/// Handles auth/validation fast-paths and falls back to Rails when Ruby jobs/broadcasts/
/// assignment creation/sanitization/attachments apply.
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
    let gscope = context_base_scope(&ctx, Some(me));
    let mut perm = DiscPerm::load(
        &call,
        &gscope,
        &CourseworkScope::default(),
        &FilesScope::default(),
    )
    .await?;
    let ctx_read = perm
        .ask(|p| context_can(p, &ctx, Some(UserId(me)), "read"))
        .await?;
    if !ctx_read {
        return Ok(unauthorized(&call));
    }

    // Topic create triggers broadcasts, stream items, materialized view job, and complex
    // assignment/group/date/attachment callbacks; hand off to Rails with named reason.
    Err(Fallback("discussion_topic#create broadcasts/streams/callbacks"))
}

/// `DiscussionTopicsController#update` (`PUT /api/v1/{courses,groups}/:id/discussion_topics/:topic_id`).
pub(crate) async fn update(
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
    let topic_id = parse_local_id(&topic_raw, "non-numeric topic_id")?;
    let pool = call.ctx.app.db.default_pool();
    let Some(topic) = ddb::find_topic(pool, ctx.context_type(), ctx.id(), topic_id, true).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    // Fast-path auth check for 403s
    let gscope = context_base_scope(&ctx, Some(me));
    let cw = CourseworkScope {
        discussion_topics: vec![topic.id],
        ..CourseworkScope::default()
    };
    let mut perm = DiscPerm::load(&call, &gscope, &cw, &FilesScope::default()).await?;
    let (ctx_read, can_update) = perm
        .ask(|p| {
            let u = Some(UserId(me));
            let cr = context_can(p, &ctx, u, "read");
            let dt = &p.facts.coursework.discussion_topics[&topic.id];
            (cr, p.grants(dt, u, "update"))
        })
        .await?;
    if !ctx_read {
        return Ok(unauthorized(&call));
    }
    if !can_update && topic.root_topic_id.is_none() && !call.params.has("assignment") {
        // Also check validation errors before 403? Actually Rails checks assignment auth then topic auth.
        // Safe to only short-circuit simple unauthorized updates with no special params.
        if !call.params.has("anonymous_state") && !call.params.has("specific_sections") {
            return Ok(unauthorized(&call));
        }
    }

    Err(Fallback("discussion_topic#update broadcasts/streams/callbacks"))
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
    let topic_id = parse_local_id(&topic_raw, "non-numeric topic_id")?;
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();

    let Some(topic) = ddb::find_topic(pool, ctx.context_type(), ctx.id(), topic_id, false).await? else {
        return Ok(call.error(ApiError::NotFound));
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
    let mut perm = DiscPerm::load(&call, &gscope, &cw, &FilesScope::default()).await?;
    let (ctx_read, can_delete) = perm
        .ask(|p| {
            let u = Some(UserId(me));
            let cr = context_can(p, &ctx, u, "read");
            let dt = &p.facts.coursework.discussion_topics[&topic.id];
            (cr, p.grants(dt, u, "delete"))
        })
        .await?;
    if !ctx_read || !can_delete {
        return Ok(unauthorized(&call));
    }

    // Fall back for graded discussions, group root discussions with child topics,
    // blueprint child courses, attachments, module/outcome content_tags, or announcements
    // whose before_save callbacks mutate title/locked.
    let class_name = if topic.is_announcement() {
        "Announcement"
    } else {
        "DiscussionTopic"
    };
    if topic.assignment_id.is_some() {
        return Err(Fallback("discussion_topic#destroy with assignment"));
    }
    if ddb::topic_has_child_topics(pool, topic.id).await? {
        return Err(Fallback("discussion_topic#destroy with child topics"));
    }
    if topic.attachment_id.is_some() {
        return Err(Fallback("discussion_topic#destroy with attachment"));
    }
    if topic.is_announcement() && topic.title.is_none() {
        return Err(Fallback("discussion_topic#destroy untitled announcement"));
    }
    if ddb::topic_has_content_tags(pool, topic.id, class_name).await? {
        return Err(Fallback("discussion_topic#destroy with content_tags"));
    }
    if let ResolvedContext::Course(c) = &ctx {
        if ddb::course_is_blueprint_child(pool, c.id).await? {
            return Err(Fallback("discussion_topic#destroy blueprint child"));
        }
        if topic.is_announcement()
            && !topic.locked
            && ddb::course_may_lock_all_announcements(pool, c.id).await?
        {
            return Err(Fallback("discussion_topic#destroy lock_all_announcements"));
        }
    }
    if ddb::any_active_notifications(pool).await? {
        return Err(Fallback("discussion_topic#destroy notifications"));
    }

    let deleted = ddb::soft_delete_topic(
        pool,
        topic.id,
        ctx.context_type(),
        ctx.id(),
        class_name,
        call.ctx.app.test_mode,
        now,
    )
    .await?;

    // In production (`!test_mode`), `SendToStream#clear_stream_items` enqueues
    // `StreamItem.delete_all_for(["DiscussionTopic", id], ["DiscussionTopic", id])`
    // so Ruby workers delete stream_items/instances and invalidate StreamItemCache in Redis.
    if !call.ctx.app.test_mode {
        let pair = canvas_jobs::ruby::RubyValue::Array(vec![
            canvas_jobs::ruby::RubyValue::Str("DiscussionTopic".into()),
            canvas_jobs::ruby::RubyValue::Int(topic.id),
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
            .map_err(|_| Fallback("discussion_topic#destroy stream_item job enqueue"))?;
    }

    let user_name = match deleted.user_id {
        Some(uid) => ddb::user_name_by_id(pool, uid).await?,
        None => None,
    };

    Ok(call.json(topic_raw_as_json(&deleted, user_name)))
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
    let topic_id = parse_local_id(&topic_raw, "non-numeric topic_id")?;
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
    let (can_read, can_dup) = perm
        .ask(|p| {
            let dt = &p.facts.coursework.discussion_topics[&topic.id];
            (
                p.grants(dt, Some(UserId(me)), "read"),
                p.grants(dt, Some(UserId(me)), "duplicate"),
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

    // Duplication copies assignments/checkpoints/sections/child topics/positions and runs callbacks.
    Err(Fallback("discussion_topic#duplicate model duplication"))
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
        order_ids.push(parse_local_id(raw, "non-numeric reorder id")?);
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
fn topic_raw_as_json(t: &TopicRow, user_name: Option<String>) -> Value {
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
    m.insert("migration_id".into(), Value::Null);
    m.insert("old_assignment_id".into(), Value::Null);
    m.insert("subtopics_refreshed_at".into(), Value::Null);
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
