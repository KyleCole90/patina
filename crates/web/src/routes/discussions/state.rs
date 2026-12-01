//! Read-state, subscription, insights, and messageable_users actions on
//! `DiscussionTopicsApiController` and `DiscussionTopicUsersController`.

use axum::http::StatusCode;
use canvas_db::discussions_store::{self as ddb, TopicParticipantUpsert};
use canvas_policy::coursework_facts::CourseworkScope;
use canvas_policy::files_facts::FilesScope;
use canvas_policy::ids::UserId;
use canvas_serializers::discussion::{
    ContextKind, DiscussionNeed, DiscussionRows, DiscussionView,
};
use serde_json::{Value, json};

use super::super::courses::{Outcome, unauthorized};
use super::entries::{check_initial_post, load_readable_topic};
use super::{
    ContextParam, DiscPerm, check_prereqs, context_base_scope, context_can,
    encryption_key, forbidden_require_initial_post, jwt_encryption_key, no_content,
    parse_local_id, resolve_context, view,
};
use crate::api::{ApiError, Call, Fallback};

/// `DiscussionTopicsApiController#mark_topic_read` & `#mark_topic_unread`.
pub(crate) async fn mark_topic_read_state(
    call: Call,
    ctx_param: ContextParam,
    topic_raw: String,
    new_state: &'static str,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = check_prereqs(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let (ctx, topic) = match load_readable_topic(&call, &ctx_param, &topic_raw, me).await? {
        Ok(pair) => pair,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    if new_state == "read" {
        if let Some(cid) = super::module_action::context_course_id(&ctx) {
            super::module_action::topic_module_action(
                &call.ctx,
                cid,
                me,
                &topic,
                super::module_action::ModuleAction::Read,
            )
            .await?;
        }
    }

    let existing = ddb::topic_participants_for_user(pool, &[topic.id], me)
        .await?
        .into_iter()
        .next();
    let cur_state = existing
        .as_ref()
        .map(|p| p.workflow_state.as_str())
        .unwrap_or("unread");
    if cur_state == new_state {
        return Ok(no_content());
    }

    let now = call.ctx.clock.now_naive();
    let asset_type = if topic.is_announcement() {
        "Announcement"
    } else {
        "DiscussionTopic"
    };
    ddb::update_stream_item_read_state(pool, asset_type, topic.id, me, new_state).await?;

    let default_unread = ddb::subentry_counts_by_topic(pool, &[topic.id])
        .await?
        .into_iter()
        .next()
        .map(|(_, c)| c as i32)
        .unwrap_or(0);
    let new_count = if topic.is_announcement() && new_state == "read" {
        Some(0)
    } else {
        None
    };

    ddb::upsert_topic_participant(
        pool,
        &TopicParticipantUpsert {
            topic_id: topic.id,
            user_id: me,
            root_account_id: topic.root_account_id,
            default_unread_count: default_unread,
            default_subscribed: topic.user_id == Some(me) && !topic.is_announcement(),
            summary_enabled: topic.summary_enabled,
            new_state: Some(new_state),
            offset: 0,
            new_count,
            subscribed: None,
            now,
        },
    )
    .await?;

    Ok(no_content())
}

/// `DiscussionTopicsApiController#mark_all_topic_read` (`PUT .../discussion_topics/read_all`).
pub(crate) async fn mark_all_topics_read(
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
    let (can_read, is_student) = perm
        .ask(|p| {
            (
                context_can(p, &ctx, Some(UserId(me)), "read"),
                context_can(p, &ctx, Some(UserId(me)), "participate_as_student"),
            )
        })
        .await?;
    if !can_read {
        return Ok(unauthorized(&call));
    }
    let only_announcements = call.params.get("only_announcements") == Some("true");
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let (topics, _) = ddb::list_context_topics(
        pool,
        &ddb::TopicsIndexQuery {
            context_type: ctx.context_type(),
            context_id: ctx.id(),
            only_announcements,
            order_by: ddb::TopicOrderBy::Position,
            pinned: ddb::PinnedFilter::Any,
            filter_unread_for: Some(me),
            restrict_announcement_dates_now: None,
            restrict_to_ids: None,
            restrict_sections_for_user: None,
            group_course_visible_root_ids: None,
            search_pattern: None,
            limit: 10_000,
            offset: 0,
        },
    )
    .await?;

    let eligible: Vec<_> = topics
        .into_iter()
        .filter(|t| {
            let published_ok = only_announcements || t.workflow_state == "active";
            let unlocked_ok = t.unlock_at.is_none_or(|u| u <= now);
            published_ok && unlocked_ok
        })
        .collect();

    if is_student {
        for t in &eligible {
            if ddb::has_context_module_tag(pool, t.id, t.assignment_id).await? {
                return Err(Fallback("mark_all_topic_read context_module_action"));
            }
        }
    }

    let ids: Vec<i64> = eligible.iter().map(|t| t.id).collect();
    let subcounts: std::collections::HashMap<i64, i64> =
        ddb::subentry_counts_by_topic(pool, &ids).await?.into_iter().collect();

    for t in &eligible {
        let asset_type = if t.is_announcement() {
            "Announcement"
        } else {
            "DiscussionTopic"
        };
        ddb::update_stream_item_read_state(pool, asset_type, t.id, me, "read").await?;
        let default_unread = subcounts.get(&t.id).copied().unwrap_or(0) as i32;
        let new_count = t.is_announcement().then_some(0);
        ddb::upsert_topic_participant(
            pool,
            &TopicParticipantUpsert {
                topic_id: t.id,
                user_id: me,
                root_account_id: t.root_account_id,
                default_unread_count: default_unread,
                default_subscribed: t.user_id == Some(me) && !t.is_announcement(),
                summary_enabled: t.summary_enabled,
                new_state: Some("read"),
                offset: 0,
                new_count,
                subscribed: None,
                now,
            },
        )
        .await?;
    }

    Ok(no_content())
}

/// `DiscussionTopicsApiController#mark_all_read` & `#mark_all_unread`.
pub(crate) async fn mark_all_read_state(
    call: Call,
    ctx_param: ContextParam,
    topic_raw: String,
    new_state: &'static str,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = check_prereqs(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let (ctx, topic) = match load_readable_topic(&call, &ctx_param, &topic_raw, me).await? {
        Ok(pair) => pair,
        Err(res) => return Ok(res),
    };
    if check_initial_post(&call, &ctx, &topic, me).await? {
        return Ok(forbidden_require_initial_post(&call));
    }
    let pool = call.ctx.app.db.default_pool();
    if new_state == "read" {
        if let Some(cid) = super::module_action::context_course_id(&ctx) {
            super::module_action::topic_module_action(
                &call.ctx,
                cid,
                me,
                &topic,
                super::module_action::ModuleAction::Read,
            )
            .await?;
        }
    }

    let forced = call
        .params
        .has("forced_read_state")
        .then(|| call.params.boolean("forced_read_state"));
    let now = call.ctx.clock.now_naive();

    let asset_type = if topic.is_announcement() {
        "Announcement"
    } else {
        "DiscussionTopic"
    };
    ddb::update_stream_item_read_state(pool, asset_type, topic.id, me, new_state).await?;
    ddb::bulk_mark_topic_entries_read_state(
        pool,
        topic.id,
        me,
        topic.root_account_id,
        new_state,
        forced,
        now,
    )
    .await?;

    let default_unread = ddb::subentry_counts_by_topic(pool, &[topic.id])
        .await?
        .into_iter()
        .next()
        .map(|(_, c)| c as i32)
        .unwrap_or(0);
    let new_count = if new_state == "unread" {
        default_unread
    } else {
        0
    };

    ddb::upsert_topic_participant(
        pool,
        &TopicParticipantUpsert {
            topic_id: topic.id,
            user_id: me,
            root_account_id: topic.root_account_id,
            default_unread_count: default_unread,
            default_subscribed: topic.user_id == Some(me) && !topic.is_announcement(),
            summary_enabled: topic.summary_enabled,
            new_state: Some(new_state),
            offset: 0,
            new_count: Some(new_count),
            subscribed: None,
            now,
        },
    )
    .await?;

    Ok(no_content())
}

/// `DiscussionTopicsApiController#mark_entry_read` & `#mark_entry_unread`.
pub(crate) async fn mark_entry_read_state(
    call: Call,
    ctx_param: ContextParam,
    topic_raw: String,
    entry_raw: String,
    new_state: &'static str,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = check_prereqs(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let (ctx, topic) = match load_readable_topic(&call, &ctx_param, &topic_raw, me).await? {
        Ok(pair) => pair,
        Err(res) => return Ok(res),
    };
    if check_initial_post(&call, &ctx, &topic, me).await? {
        return Ok(forbidden_require_initial_post(&call));
    }

    let entry_id = parse_local_id(&entry_raw, "non-numeric entry_id")?;
    let pool = call.ctx.app.db.default_pool();
    let Some(entry) = ddb::find_entry_in_topic(pool, topic.id, entry_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let gscope = context_base_scope(&ctx, Some(me));
    let cw = CourseworkScope {
        discussion_topics: vec![topic.id],
        discussion_entries: vec![entry.id],
        assignments: topic.assignment_id.into_iter().collect(),
        ..CourseworkScope::default()
    };
    let mut perm = DiscPerm::load(&call, &gscope, &cw, &FilesScope::default()).await?;
    let can_read = perm
        .ask(|p| {
            let de = &p.facts.coursework.discussion_entries[&entry.id];
            p.grants(de, Some(UserId(me)), "read")
        })
        .await?;
    if !can_read {
        return Ok(unauthorized(&call));
    }

    let existing = ddb::entry_participants_for_user(pool, &[entry.id], me)
        .await?
        .into_iter()
        .next();
    let cur_state = existing
        .as_ref()
        .map(|ep| ep.workflow_state.as_str())
        .unwrap_or("unread");
    if cur_state == new_state {
        return Ok(no_content());
    }

    let forced = call
        .params
        .has("forced_read_state")
        .then(|| call.params.boolean("forced_read_state"));
    let now = call.ctx.clock.now_naive();

    let changed = ddb::upsert_entry_read_state(
        pool,
        entry.id,
        me,
        entry.root_account_id,
        new_state,
        forced,
        now,
    )
    .await?;

    ddb::update_stream_item_read_state(pool, "DiscussionEntry", entry.id, me, new_state).await?;

    if changed {
        let default_unread = ddb::subentry_counts_by_topic(pool, &[topic.id])
            .await?
            .into_iter()
            .next()
            .map(|(_, c)| c as i32)
            .unwrap_or(0);
        let offset = if new_state == "unread" { 1 } else { -1 };
        ddb::upsert_topic_participant(
            pool,
            &TopicParticipantUpsert {
                topic_id: topic.id,
                user_id: me,
                root_account_id: topic.root_account_id,
                default_unread_count: default_unread,
                default_subscribed: topic.user_id == Some(me) && !topic.is_announcement(),
                summary_enabled: topic.summary_enabled,
                new_state: None,
                offset,
                new_count: None,
                subscribed: None,
                now,
            },
        )
        .await?;
    }

    Ok(no_content())
}

/// `DiscussionTopicsApiController#subscribe_topic` & `#unsubscribe_topic`.
pub(crate) async fn set_subscribed(
    call: Call,
    ctx_param: ContextParam,
    topic_raw: String,
    subscribed: bool,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = check_prereqs(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let (ctx, topic) = match load_readable_topic(&call, &ctx_param, &topic_raw, me).await? {
        Ok(pair) => pair,
        Err(res) => return Ok(res),
    };
    if subscribed && check_initial_post(&call, &ctx, &topic, me).await? {
        return Ok(forbidden_require_initial_post(&call));
    }

    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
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
            ..DiscussionNeed::default()
        },
        call.ctx.domain_root_account.id,
        now,
    )
    .await?;

    let (gs, cw, fs) = drows.policy_scopes(Some(me), call.ctx.domain_root_account.id);
    let mut perm = DiscPerm::load(&call, &gs, &cw, &fs).await?;
    let enc_key = encryption_key(&call)?;
    let jwt_key = jwt_encryption_key()?;
    let (already_in_state, hold) = perm
        .ask(|p| {
            let v = view(&call, p, &drows.base);
            let dv = DiscussionView {
                view: &v,
                rows: &drows,
                encryption_key: enc_key,
                jwt_key,
            };
            let t = drows.topics.get(&topic.id).unwrap();
            let obj = dv.discussion_topic_api_json(
                topic.id,
                &canvas_serializers::discussion::TopicArgs {
                    context: Some(ctx.kind()),
                    include_assignment: false,
                    exclude_messages: true,
                    ..Default::default()
                },
            );
            let cur_sub = obj
                .ok()
                .and_then(|m| m.get("subscribed").and_then(Value::as_bool))
                .unwrap_or(false);
            (cur_sub == subscribed, dv.subscription_hold(t))
        })
        .await?;

    if already_in_state {
        return Ok(no_content());
    }

    // Root group discussion topic: subscribe/unsubscribe user's child topic
    if topic.root_topic() {
        let kids = ddb::child_topics_for_roots(pool, &[topic.id]).await?;
        let target_child = kids
            .iter()
            .find(|(_, _, gid)| drows.viewer_group_ids.contains(gid))
            .map(|(_, cid, _)| *cid);
        let Some(child_id) = target_child else {
            return Ok(call.enc.render(
                StatusCode::BAD_REQUEST,
                json!({
                    "errors": {
                        "discussion_topic_id": [
                            { "attribute": "discussion_topic_id", "message": "no child topic found", "type": "no child topic found" }
                        ]
                    }
                }),
            ));
        };
        let child_unread = ddb::subentry_counts_by_topic(pool, &[child_id])
            .await?
            .into_iter()
            .next()
            .map(|(_, c)| c as i32)
            .unwrap_or(0);
        ddb::upsert_topic_participant(
            pool,
            &TopicParticipantUpsert {
                topic_id: child_id,
                user_id: me,
                root_account_id: topic.root_account_id,
                default_unread_count: child_unread,
                default_subscribed: false,
                summary_enabled: topic.summary_enabled,
                new_state: None,
                offset: 0,
                new_count: None,
                subscribed: Some(subscribed),
                now,
            },
        )
        .await?;
        return Ok(no_content());
    }

    let _ = hold;
    let default_unread = drows.subentry_counts.get(&topic.id).copied().unwrap_or(0) as i32;
    ddb::upsert_topic_participant(
        pool,
        &TopicParticipantUpsert {
            topic_id: topic.id,
            user_id: me,
            root_account_id: topic.root_account_id,
            default_unread_count: default_unread,
            default_subscribed: topic.user_id == Some(me) && !topic.is_announcement(),
            summary_enabled: topic.summary_enabled,
            new_state: None,
            offset: 0,
            new_count: None,
            subscribed: Some(subscribed),
            now,
        },
    )
    .await?;
    Ok(no_content())
}

async fn user_can_access_insights(
    call: &Call,
    ctx: &super::ResolvedContext,
    topic: &ddb::TopicRow,
    me: i64,
) -> Result<bool, Fallback> {
    if topic.is_announcement() {
        return Ok(false);
    }
    let super::ResolvedContext::Course(course) = ctx else {
        return Ok(false);
    };
    let gscope = context_base_scope(ctx, Some(me));
    let mut perm = DiscPerm::load(
        call,
        &gscope,
        &CourseworkScope::default(),
        &FilesScope::default(),
    )
    .await?;
    let course_target = canvas_flags::Target::load(
        &perm.env,
        canvas_db::feature_flags::ContextRef::Course(course.id),
    )
    .await?
    .ok_or(Fallback("insights course target missing"))?;
    if !perm
        .env
        .feature_enabled(&course_target, "discussion_insights")
        .await?
    {
        return Ok(false);
    }
    let read_as_admin = perm
        .ask(|p| context_can(p, ctx, Some(UserId(me)), "read_as_admin"))
        .await?;
    if read_as_admin {
        return Ok(true);
    }
    let pool = call.ctx.app.db.default_pool();
    Ok(ddb::user_is_course_instructor(pool, course.id, me).await?)
}

/// `DiscussionTopicsApiController#insight` (`GET .../insights`).
pub(crate) async fn insight(
    call: Call,
    course_raw: String,
    topic_raw: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = check_prereqs(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let (ctx, topic) =
        match load_readable_topic(&call, &ContextParam::Course(course_raw), &topic_raw, me).await? {
            Ok(pair) => pair,
            Err(res) => return Ok(res),
        };
    if check_initial_post(&call, &ctx, &topic, me).await? {
        return Ok(forbidden_require_initial_post(&call));
    }
    if !user_can_access_insights(&call, &ctx, &topic, me).await? {
        return Ok(unauthorized(&call));
    }

    let pool = call.ctx.app.db.default_pool();
    let Some(ins) = ddb::latest_insight(pool, topic.id).await? else {
        return Ok(call.json(json!({ "workflow_state": Value::Null })));
    };
    if matches!(ins.workflow_state.as_str(), "completed" | "failed") {
        let super::ResolvedContext::Course(course) = &ctx else {
            return Err(Fallback("discussion_topic#insight PromptPresenter"));
        };
        let (needs, ids) = super::llm_summary::insight_processing(pool, topic.id, course.id, ins.id).await?;
        return Ok(call.json(json!({
            "workflow_state": ins.workflow_state,
            "needs_processing": needs,
            "student_ids_needs_processing": ids,
        })));
    }
    Ok(call.json(json!({ "workflow_state": ins.workflow_state })))
}

/// `DiscussionTopicsApiController#insight_entries` (`GET .../insights/entries`).
pub(crate) async fn insight_entries(
    call: Call,
    course_raw: String,
    topic_raw: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = check_prereqs(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let (ctx, topic) =
        match load_readable_topic(&call, &ContextParam::Course(course_raw), &topic_raw, me).await? {
            Ok(pair) => pair,
            Err(res) => return Ok(res),
        };
    if check_initial_post(&call, &ctx, &topic, me).await? {
        return Ok(forbidden_require_initial_post(&call));
    }
    if !user_can_access_insights(&call, &ctx, &topic, me).await? {
        return Ok(unauthorized(&call));
    }

    let pool = call.ctx.app.db.default_pool();
    let Some(ins) = ddb::latest_insight(pool, topic.id).await? else {
        return Ok(call.json(Value::Array(vec![])));
    };
    let rows = ddb::processed_insight_entries(pool, topic.id, ins.id, "en").await?;
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        let eval: Value = serde_json::from_str(&r.ai_evaluation_text)
            .unwrap_or(Value::Object(Default::default()));
        let mut m = serde_json::Map::new();
        m.insert("id".into(), r.id.into());
        m.insert("entry_id".into(), r.discussion_entry_id.into());
        m.insert(
            "entry_content".into(),
            r.version_message.map_or(Value::Null, Value::String),
        );
        m.insert(
            "entry_updated_at".into(),
            canvas_serializers::time(Some(r.version_updated_at)),
        );
        m.insert(
            "student_id".into(),
            r.entry_user_id.map_or(Value::Null, Into::into),
        );
        m.insert(
            "student_name".into(),
            r.user_short_name
                .or(r.user_name)
                .map_or(Value::Null, Value::String),
        );
        m.insert(
            "relevance_ai_classification".into(),
            eval.get("final_label").cloned().unwrap_or(Value::Null),
        );
        m.insert(
            "relevance_ai_evaluation_notes".into(),
            eval.get("feedback").cloned().unwrap_or(Value::Null),
        );
        m.insert(
            "relevance_human_reviewer".into(),
            r.ai_evaluation_human_reviewer_id
                .map_or(Value::Null, Into::into),
        );
        m.insert(
            "relevance_human_feedback_liked".into(),
            r.ai_evaluation_human_feedback_liked.into(),
        );
        m.insert(
            "relevance_human_feedback_disliked".into(),
            r.ai_evaluation_human_feedback_disliked.into(),
        );
        m.insert(
            "relevance_human_feedback_notes".into(),
            Value::String(r.ai_evaluation_human_feedback_notes),
        );
        out.push(Value::Object(m));
    }
    Ok(call.json(Value::Array(out)))
}

/// `DiscussionTopicUsersController#search` (`GET .../messageable_users`).
pub(crate) async fn messageable_users(
    call: Call,
    ctx_param: ContextParam,
    topic_raw: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = check_prereqs(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let (ctx, topic) = match load_readable_topic(&call, &ctx_param, &topic_raw, me).await? {
        Ok(pair) => pair,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    // `messageable_users_in_discussion_scope`: the course's messageable users that the
    // topic is `visible_for?`. Served when that is everyone: a published, ungraded,
    // unsectioned course topic, default `read_forum`, and only active enrollments.
    let super::ResolvedContext::Course(course) = &ctx else {
        return Err(Fallback("MessageableUser::Calculator group topic"));
    };
    if topic.workflow_state != "active"
        || topic.is_announcement()
        || topic.is_section_specific
        || topic.only_visible_to_overrides
        || topic.assignment_id.is_some()
        || ddb::read_forum_overridden(pool).await?
        || ddb::course_has_partial_enrollments(pool, course.id).await?
    {
        return Err(Fallback("MessageableUser::Calculator"));
    }
    if call.params.get("page").is_some_and(|p| p != "first") {
        return Err(Fallback("MessageableUser::Calculator page"));
    }
    let mut ab = crate::routes::inbox::address_book::AddressBook::load(&call, me, &[course.id], &[]).await?;
    let search = call.params.get("search");
    let users: Vec<_> = ab
        .users_in_context(pool, &format!("course_{}", course.id), false, true, true, false)
        .await?
        .into_iter()
        .filter(|e| crate::routes::inbox::address_book::user_matches_search(&e.user, search))
        .collect();
    // `MessageableUser.where(id: visible_user_ids)` has no ORDER BY: Postgres returns
    // fresh rows in id order, so that is the deterministic order used here
    let mut users = users;
    users.sort_by_key(|e| e.user.id);

    // `Api.paginate` over `BookmarkedCollection.wrap(MessageableUser::Bookmarker, scope)`
    let per_page: usize = match call.params.get("per_page") {
        None => crate::api::paginate::PER_PAGE as usize,
        Some(raw) => match crate::api::paginate::ruby_to_i(raw) {
            n if n <= 0 => crate::api::paginate::PER_PAGE as usize,
            n => n.clamp(1, crate::api::paginate::MAX_PER_PAGE) as usize,
        },
    };
    let page = &users[..users.len().min(per_page)];
    let next = (users.len() > per_page).then(|| {
        let last = &page[page.len() - 1].user;
        crate::routes::inbox::address_book::encode_bookmark(&json!([last.sortable_name.clone().unwrap_or_default(), last.id]))
    });
    let root = canvas_db::inbox_store::find_account(pool, call.ctx.domain_root_account.id)
        .await?
        .ok_or(Fallback("root account row"))?;
    let can_add_pronouns = canvas_policy::facts::Settings::parse(root.settings.as_deref()).truthy("can_add_pronouns");
    // `conversation_user_json` with no contexts or avatars
    let out: Vec<Value> = page
        .iter()
        .map(|e| {
            json!({
                "id": e.user.id,
                "name": crate::routes::inbox::serialize::user_short_name(&e.user),
                "full_name": e.user.name,
                "pronouns": crate::routes::inbox::format_pronouns(e.user.pronouns.as_deref(), can_add_pronouns),
            })
        })
        .collect();
    // `messageable_user_pagination_url` is the context's topics URL
    let base_url = format!("{}/api/v1/courses/{}/discussion_topics", call.origin, course.id);
    let link = crate::routes::inbox::address_book::build_bookmarked_link_header(&base_url, &call.params, per_page, "first", next.as_deref());
    Ok(crate::api::with_link(call.json(Value::Array(out)), &link))
}

const SUMMARY_REFINED_CONFIG_VERSION: &str = "refined-V2_A";

async fn user_can_summarize(
    call: &Call,
    ctx: &super::ResolvedContext,
    topic: &ddb::TopicRow,
    me: i64,
) -> Result<bool, Fallback> {
    if topic.is_announcement() {
        return Ok(false);
    }
    let super::ResolvedContext::Course(course) = ctx else {
        return Ok(false);
    };
    let gscope = context_base_scope(ctx, Some(me));
    let mut perm = DiscPerm::load(
        call,
        &gscope,
        &CourseworkScope::default(),
        &FilesScope::default(),
    )
    .await?;
    let course_target = canvas_flags::Target::load(
        &perm.env,
        canvas_db::feature_flags::ContextRef::Course(course.id),
    )
    .await?
    .ok_or(Fallback("summary course target missing"))?;
    if !perm
        .env
        .feature_enabled(&course_target, "discussion_summary")
        .await?
    {
        return Ok(false);
    }
    let read_as_admin = perm
        .ask(|p| context_can(p, ctx, Some(UserId(me)), "read_as_admin"))
        .await?;
    if read_as_admin {
        return Ok(true);
    }
    let pool = call.ctx.app.db.default_pool();
    Ok(ddb::user_is_course_instructor(pool, course.id, me).await?)
}

/// `DiscussionTopicsApiController#find_summary` (`GET .../summaries`).
pub(crate) async fn find_summary(
    call: Call,
    course_raw: String,
    topic_raw: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = check_prereqs(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let (ctx, topic) =
        match load_readable_topic(&call, &ContextParam::Course(course_raw), &topic_raw, me).await? {
            Ok(pair) => pair,
            Err(res) => return Ok(res),
        };
    if check_initial_post(&call, &ctx, &topic, me).await? {
        return Ok(forbidden_require_initial_post(&call));
    }
    if !user_can_summarize(&call, &ctx, &topic, me).await? {
        return Ok(unauthorized(&call));
    }
    let pool = call.ctx.app.db.default_pool();
    match ddb::find_latest_discussion_summary(pool, topic.id, me, SUMMARY_REFINED_CONFIG_VERSION)
        .await?
    {
        Some((_, Some(_))) => Err(Fallback("discussion_topic#find_summary existing summary hash")),
        _ => Ok(call
            .enc
            .render(StatusCode::NOT_FOUND, json!({ "error": "No summary found." }))),
    }
}

/// `DiscussionTopicsApiController#find_or_create_summary` (`POST .../summaries`).
pub(crate) async fn find_or_create_summary(
    call: Call,
    course_raw: String,
    topic_raw: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = check_prereqs(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let (ctx, topic) =
        match load_readable_topic(&call, &ContextParam::Course(course_raw), &topic_raw, me).await? {
            Ok(pair) => pair,
            Err(res) => return Ok(res),
        };
    if check_initial_post(&call, &ctx, &topic, me).await? {
        return Ok(forbidden_require_initial_post(&call));
    }
    if !user_can_summarize(&call, &ctx, &topic, me).await? {
        return Ok(unauthorized(&call));
    }
    let super::ResolvedContext::Course(course) = &ctx else {
        return Err(Fallback("discussion_topic#find_or_create_summary LLM call"));
    };
    super::llm_summary::generate(&call, topic.id, course.root_account_id, me).await
}
