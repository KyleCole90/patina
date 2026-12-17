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
    // stream items store the base class, DiscussionTopic, for announcements too
    ddb::update_stream_item_read_state(pool, "DiscussionTopic", topic.id, me, new_state).await?;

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
    let can_read = perm.ask(|p| context_can(p, &ctx, Some(UserId(me)), "read")).await?;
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
            let unlocked_ok = t.unlock_at.is_none_or(|u| u <= now.into());
            published_ok && unlocked_ok
        })
        .collect();

    let ids: Vec<i64> = eligible.iter().map(|t| t.id).collect();
    let subcounts: std::collections::HashMap<i64, i64> =
        ddb::subentry_counts_by_topic(pool, &ids).await?.into_iter().collect();
    let already_read: std::collections::HashSet<i64> = ddb::topic_participants_for_user(pool, &ids, me)
        .await?
        .into_iter()
        .filter(|p| p.workflow_state == "read")
        .map(|p| p.discussion_topic_id)
        .collect();

    // `update_for` itself skips a user who isn't a student of the course
    let module_course = super::module_action::context_course_id(&ctx);
    for t in &eligible {
        // `change_read_state("read")` runs `context_module_action(user, :read)` first
        if let Some(course_id) = module_course {
            super::module_action::topic_module_action(&call.ctx, course_id, me, t, super::module_action::ModuleAction::Read)
                .await
                .map_err(Fallback::after_write)?;
        }
        // `return true if new_state == read_state(current_user)`: a read topic with unread entries
        if already_read.contains(&t.id) {
            continue;
        }
        // stream items store the base class, DiscussionTopic, for announcements too
        ddb::update_stream_item_read_state(pool, "DiscussionTopic", t.id, me, "read").await?;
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

    // stream items store the base class, DiscussionTopic, for announcements too
    ddb::update_stream_item_read_state(pool, "DiscussionTopic", topic.id, me, new_state).await?;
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

    let entry_id = parse_local_id(&entry_raw)?;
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

fn topic_course_ids(ctx: &super::ResolvedContext) -> Option<(i64, i64)> {
    match ctx {
        super::ResolvedContext::Course(c) => Some((c.id, c.root_account_id)),
        super::ResolvedContext::Group(g) if g.context_type == "Course" => {
            Some((g.context_id, g.root_account_id))
        }
        _ => None,
    }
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
    let Some((course_id, _)) = topic_course_ids(ctx) else {
        return Ok(false);
    };
    let gscope = canvas_policy::enrollment_facts::GroupScope {
        courses: vec![canvas_policy::ids::CourseId(course_id)],
        users: vec![UserId(me)],
        ..canvas_policy::enrollment_facts::GroupScope::default()
    };
    let mut perm = DiscPerm::load(
        call,
        &gscope,
        &CourseworkScope::default(),
        &FilesScope::default(),
    )
    .await?;
    let course_target = canvas_flags::Target::existing(
        &perm.env,
        canvas_db::feature_flags::ContextRef::Course(course_id),
    )
    .await?;
    if !perm
        .env
        .feature_enabled(&course_target, "discussion_insights")
        .await?
    {
        return Ok(false);
    }
    let read_as_admin = perm
        .ask(|p| p.grants(&p.facts.courses[&canvas_policy::ids::CourseId(course_id)], Some(UserId(me)), "read_as_admin"))
        .await?;
    if read_as_admin {
        return Ok(true);
    }
    let pool = call.ctx.app.db.default_pool();
    Ok(ddb::user_is_course_instructor(pool, course_id, me).await?)
}

/// `DiscussionTopicsApiController#insight` (`GET .../insights`).
pub(crate) async fn insight(
    call: Call,
    ctx_param: ContextParam,
    topic_raw: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = check_prereqs(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let (ctx, topic) =
        match load_readable_topic(&call, &ctx_param, &topic_raw, me).await? {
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
        let Some((course_id, _)) = topic_course_ids(&ctx) else {
            return Ok(unauthorized(&call));
        };
        let (needs, ids) = super::llm_summary::insight_processing(pool, topic.id, course_id, ins.id).await?;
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
    ctx_param: ContextParam,
    topic_raw: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = check_prereqs(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let (ctx, topic) =
        match load_readable_topic(&call, &ctx_param, &topic_raw, me).await? {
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
    use crate::routes::inbox::address_book::{AddressBook, decode_bookmark, encode_bookmark, user_matches_search};
    let mut scope = context_base_scope(&ctx, Some(me));
    let cw = CourseworkScope {
        discussion_topics: vec![topic.id],
        assignments: topic.assignment_id.into_iter().collect(),
        ..CourseworkScope::default()
    };
    // DiscussionTopic#address_book_context_for: a section assignment is
    // searched through the sections the caller can see, not the whole course.
    let targets = match &ctx {
        super::ResolvedContext::Group(g) => vec![format!("group_{}", g.id)],
        super::ResolvedContext::Course(c) => {
            let mut sections = None;
            if topic.only_visible_to_overrides {
                let policy = DiscPerm::load(&call, &scope, &cw, &FilesScope::default()).await?;
                let overrides: Vec<_> = policy.facts.coursework.overrides.iter()
                    .filter(|o| o.discussion_topic_id == Some(topic.id)
                        || (topic.assignment_id.is_some() && o.assignment_id == topic.assignment_id))
                    .collect();
                if overrides.iter().all(|o| o.set_type == "CourseSection") {
                    let visible = ddb::course_visible_section_ids(pool, c.id, me).await?;
                    sections = Some(overrides.iter().filter_map(|o| o.set_id)
                        .filter(|id| visible.as_ref().is_none_or(|v| v.contains(id)))
                        .collect::<Vec<_>>());
                }
            }
            if sections.is_none() && topic.is_section_specific {
                let mut ids = ddb::topic_section_visibility_ids(pool, topic.id).await?;
                let instructor = ddb::user_is_course_instructor(pool, c.id, me).await?;
                if !instructor || ddb::course_visibility_limited_to_sections(pool, c.id, me).await? {
                    let enrolled = ddb::user_enrolled_section_ids(pool, c.id, &[me]).await?;
                    ids.retain(|id| enrolled.contains(id));
                }
                sections = Some(ids);
            }
            match sections {
                Some(ids) => ids.into_iter().map(|id| format!("section_{id}")).collect(),
                None => vec![format!("course_{}", c.id)],
            }
        }
    };
    let courses: Vec<_> = scope.courses.iter().map(|c| c.0).collect();
    let mut ab = AddressBook::load(&call, me, &courses, &scope.groups).await?;
    let search = call.params.get("search");
    let mut users = Vec::new();
    for target in targets {
        let candidates = ab.users_in_context(pool, &target, false, !target.starts_with("section_"), true, false).await?;
        users.extend(candidates.into_iter().filter(|e| user_matches_search(&e.user, search)));
    }
    // The final MessageableUser.where(id: visible_user_ids) deduplicates
    // enrollments and has no explicit order.
    users.sort_by_key(|e| e.user.id);
    users.dedup_by_key(|e| e.user.id);
    scope.users.extend(users.iter().filter(|e| e.user.id != me).map(|e| UserId(e.user.id)));
    let mut policy = DiscPerm::load(&call, &scope, &cw, &FilesScope::default()).await?;
    let visible = policy.ask(|p| {
        let dt = &p.facts.coursework.discussion_topics[&topic.id];
        users.iter().filter(|e| p.topic_visible(dt, Some(UserId(e.user.id))))
            .map(|e| e.user.id).collect::<std::collections::HashSet<_>>()
    }).await?;
    users.retain(|e| visible.contains(&e.user.id));

    if call.params.get("page").is_some_and(crate::api::paginate::bookmark_page_invalid) {
        return Ok(call.error(crate::api::paginate::invalid_page()));
    }
    let mut current = "first".to_owned();
    if let Some(bm) = decode_bookmark(call.params.get("page").unwrap_or(""))? {
        if let Some([Value::String(name), Value::Number(id)]) = bm.as_array().map(Vec::as_slice) {
            if let Some(id) = id.as_i64() {
                current = encode_bookmark(&bm);
                users.retain(|e| {
                    let other = e.user.sortable_name.as_deref().unwrap_or_default();
                    let cmp = canvas_core::icu_collation::compare(other, name).unwrap_or_else(|| other.cmp(name));
                    cmp.is_gt() || (cmp.is_eq() && e.user.id > id)
                });
            }
        }
    }

    // `Api.paginate` over `BookmarkedCollection.wrap(MessageableUser::Bookmarker, scope)`
    let per_page: usize = match call.params.get("per_page") {
        None => crate::api::paginate::PER_PAGE as usize,
        Some(raw) => match crate::api::paginate::ruby_to_i(raw) {
            n if n <= 0 => crate::api::paginate::PER_PAGE as usize,
            n => n.clamp(1, crate::api::paginate::MAX_PER_PAGE) as usize,
        },
    };
    // The discussion calculator replaces the ordered relation with
    // MessageableUser.where(id: visible_user_ids). Preserve the order of
    // that final query, including the extra record fetched by the pager.
    let ids: Vec<_> = users.iter().map(|e| e.user.id).collect();
    let order = ddb::messageable_user_ids(pool, &ids, per_page as i64 + 1).await?;
    let mut by_id: std::collections::HashMap<_, _> = users.into_iter().map(|e| (e.user.id, e)).collect();
    let users: Vec<_> = order.iter().filter_map(|id| by_id.remove(id)).collect();
    let page = &users[..users.len().min(per_page)];
    let next = (users.len() > per_page).then(|| {
        let last = &page[page.len() - 1].user;
        crate::routes::inbox::address_book::encode_bookmark(&json!([last.sortable_name.clone().unwrap_or_default(), last.id]))
    });
    let root = canvas_db::inbox_store::find_account(pool, call.ctx.domain_root_account.id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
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
    let base_url = format!("{}{}/discussion_topics", call.origin, ctx.api_prefix());
    let link = crate::routes::inbox::address_book::build_bookmarked_link_header(&base_url, &call.params, per_page, &current, next.as_deref());
    Ok(crate::api::with_link(call.json(Value::Array(out)), &link))
}

async fn user_can_summarize(
    call: &Call,
    ctx: &super::ResolvedContext,
    topic: &ddb::TopicRow,
    me: i64,
) -> Result<bool, Fallback> {
    if topic.is_announcement() {
        return Ok(false);
    }
    let Some((course_id, _)) = topic_course_ids(ctx) else {
        return Ok(false);
    };
    let gscope = canvas_policy::enrollment_facts::GroupScope {
        courses: vec![canvas_policy::ids::CourseId(course_id)],
        users: vec![UserId(me)],
        ..canvas_policy::enrollment_facts::GroupScope::default()
    };
    let mut perm = DiscPerm::load(
        call,
        &gscope,
        &CourseworkScope::default(),
        &FilesScope::default(),
    )
    .await?;
    let course_target = canvas_flags::Target::existing(
        &perm.env,
        canvas_db::feature_flags::ContextRef::Course(course_id),
    )
    .await?;
    if !perm
        .env
        .feature_enabled(&course_target, "discussion_summary")
        .await?
    {
        return Ok(false);
    }
    let read_as_admin = perm
        .ask(|p| p.grants(&p.facts.courses[&canvas_policy::ids::CourseId(course_id)], Some(UserId(me)), "read_as_admin"))
        .await?;
    if read_as_admin {
        return Ok(true);
    }
    let pool = call.ctx.app.db.default_pool();
    Ok(ddb::user_is_course_instructor(pool, course_id, me).await?)
}

/// `DiscussionTopicsApiController#find_summary` (`GET .../summaries`).
pub(crate) async fn find_summary(
    call: Call,
    ctx_param: ContextParam,
    topic_raw: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = check_prereqs(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let (ctx, topic) =
        match load_readable_topic(&call, &ctx_param, &topic_raw, me).await? {
            Ok(pair) => pair,
            Err(res) => return Ok(res),
        };
    if check_initial_post(&call, &ctx, &topic, me).await? {
        return Ok(forbidden_require_initial_post(&call));
    }
    if !user_can_summarize(&call, &ctx, &topic, me).await? {
        return Ok(unauthorized(&call));
    }
    let Some((course_id, _)) = topic_course_ids(&ctx) else {
        return Ok(unauthorized(&call));
    };
    super::llm_summary::find(&call, topic.id, course_id, me).await
}

/// `DiscussionTopicsApiController#find_or_create_summary` (`POST .../summaries`).
pub(crate) async fn find_or_create_summary(
    call: Call,
    ctx_param: ContextParam,
    topic_raw: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = check_prereqs(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let (ctx, topic) =
        match load_readable_topic(&call, &ctx_param, &topic_raw, me).await? {
            Ok(pair) => pair,
            Err(res) => return Ok(res),
        };
    if check_initial_post(&call, &ctx, &topic, me).await? {
        return Ok(forbidden_require_initial_post(&call));
    }
    if !user_can_summarize(&call, &ctx, &topic, me).await? {
        return Ok(unauthorized(&call));
    }
    let Some((course_id, root_account_id)) = topic_course_ids(&ctx) else {
        return Ok(unauthorized(&call));
    };
    super::llm_summary::generate(&call, topic.id, course_id, root_account_id, me).await
}

/// `DiscussionTopicsApiController#disable_summary` (`PUT .../summaries/disable`).
pub(crate) async fn disable_summary(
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
    if check_initial_post(&call, &ctx, &topic, me).await? {
        return Ok(forbidden_require_initial_post(&call));
    }
    if !user_can_summarize(&call, &ctx, &topic, me).await? {
        return Ok(unauthorized(&call));
    }
    let pool = call.ctx.app.db.default_pool();
    if topic.summary_enabled {
        ddb::set_topic_summary_enabled(pool, topic.id, false, call.ctx.clock.now_naive()).await?;
    }
    Ok(call.json(json!({ "success": true })))
}

/// `DiscussionTopicsApiController#summary_feedback` (`POST .../summaries/:summary_id/feedback`).
pub(crate) async fn summary_feedback(
    call: Call,
    ctx_param: ContextParam,
    topic_raw: String,
    summary_raw: String,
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
    if !user_can_summarize(&call, &ctx, &topic, me).await? {
        return Ok(unauthorized(&call));
    }
    let pool = call.ctx.app.db.default_pool();
    let summary_id = match summary_raw.parse::<i64>() {
        Ok(id) => id,
        Err(_) => {
            return Ok(call.enc.render(
                StatusCode::NOT_FOUND,
                json!({ "error": "Summary not found." }),
            ));
        }
    };
    let Some((_, root_account_id)) = ddb::find_summary_for_topic(pool, topic.id, summary_id).await? else {
        return Ok(call.enc.render(
            StatusCode::NOT_FOUND,
            json!({ "error": "Summary not found." }),
        ));
    };
    let action = match call.params.value("_action") {
        None | Some(crate::api::Param::Null) => return Err(Fallback::nil_method("to_sym")),
        Some(crate::api::Param::Str(action)) => action.as_str(),
        Some(other) => return Err(Fallback::no_method_on("to_sym", other)),
    };

    let existing = ddb::find_summary_feedback(pool, summary_id, me).await?;
    let (mut liked, mut disliked, mut summary_disabled, mut comment) = match &existing {
        Some(f) => (f.liked, f.disliked, f.summary_disabled, f.comment.clone()),
        None => (false, false, false, None),
    };
    let now = call.ctx.clock.now_naive();
    let saved = match action {
        "seen" => match existing {
            Some(f) => f,
            None => {
                ddb::upsert_summary_feedback(
                    pool, summary_id, me, root_account_id, liked, disliked, summary_disabled, comment.as_deref(), now,
                )
                .await?
            }
        },
        "like" => {
            liked = true;
            disliked = false;
            ddb::upsert_summary_feedback(
                pool, summary_id, me, root_account_id, liked, disliked, summary_disabled, None, now,
            )
            .await?
        }
        "dislike" => {
            liked = false;
            disliked = true;
            ddb::upsert_summary_feedback(
                pool, summary_id, me, root_account_id, liked, disliked, summary_disabled, comment.as_deref(), now,
            )
            .await?
        }
        "add_comment" => {
            let text = call.params.get("comment").unwrap_or("");
            if text.trim().is_empty() {
                return Ok(call.enc.render(
                    StatusCode::BAD_REQUEST,
                    json!({ "error": "Comment is required." }),
                ));
            }
            if !disliked {
                return Ok(call.enc.render(
                    StatusCode::BAD_REQUEST,
                    json!({ "error": "Validation failed: " }),
                ));
            }
            if text.chars().count() > 1024 {
                return Ok(call.enc.render(
                    StatusCode::BAD_REQUEST,
                    json!({ "error": "Validation failed: Comment is too long (maximum is 1024 characters)" }),
                ));
            }
            comment = Some(text.to_string());
            ddb::upsert_summary_feedback(
                pool, summary_id, me, root_account_id, liked, disliked, summary_disabled, comment.as_deref(), now,
            )
            .await?
        }
        "reset_like" => {
            liked = false;
            disliked = false;
            ddb::upsert_summary_feedback(
                pool, summary_id, me, root_account_id, liked, disliked, summary_disabled, None, now,
            )
            .await?
        }
        "disable_summary" => {
            summary_disabled = true;
            ddb::upsert_summary_feedback(
                pool, summary_id, me, root_account_id, liked, disliked, summary_disabled, comment.as_deref(), now,
            )
            .await?
        }
        _ => {
            return Ok(call.enc.render(
                StatusCode::BAD_REQUEST,
                json!({ "error": "Invalid action." }),
            ));
        }
    };
    Ok(call.json(json!({
        "liked": saved.liked,
        "disliked": saved.disliked,
        "comment": saved.comment,
    })))
}

/// `DiscussionTopicsApiController#insight_generation` (`POST .../insights`).
pub(crate) async fn insight_generation(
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
    if check_initial_post(&call, &ctx, &topic, me).await? {
        return Ok(forbidden_require_initial_post(&call));
    }
    if !user_can_access_insights(&call, &ctx, &topic, me).await? {
        return Ok(unauthorized(&call));
    }
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let shard_opt = canvas_jobs::ruby::shard_id_from_default(default_shard);

    let mut tx = pool.begin().await.map_err(Fallback::after_write)?;
    let insight_id = ddb::create_insight(&mut tx, topic.id, me, topic.root_account_id, now).await?;
    let job = canvas_jobs::ruby::RubyJob::PerformableMethod(
        canvas_jobs::ruby::PerformableMethod::on_record("DiscussionTopicInsight", insight_id, "generate"),
    );
    let opts = canvas_jobs::ruby::RubyOptions {
        priority: canvas_jobs::queue::priority::HIGH,
        singleton: Some(format!("discussion_topic:insight_generation_for_topic:{}", topic.id)),
        strand: canvas_jobs::queue::Strand::N(
            "discussion_topic:insight_generation:".into(),
            Some("1".into()),
        ),
        shard_id: shard_opt,
        ..canvas_jobs::ruby::RubyOptions::default()
    };
    canvas_jobs::ruby::enqueue(&mut tx, &job, &opts, now)
        .await
        .map_err(Fallback::after_write)?;
    tx.commit().await?;
    Ok(call.json(json!({})))
}

/// `DiscussionTopicsApiController#insight_entry_update` (`PUT .../insights/entries/:entry_id`).
pub(crate) async fn insight_entry_update(
    call: Call,
    ctx_param: ContextParam,
    topic_raw: String,
    entry_raw: String,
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
    if !user_can_access_insights(&call, &ctx, &topic, me).await? {
        return Ok(unauthorized(&call));
    }
    let entry_id = parse_local_id(&entry_raw)?;
    let pool = call.ctx.app.db.default_pool();
    if ddb::find_insight_entry_for_topic(pool, topic.id, entry_id).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }
    let action = call.params.get("relevance_human_feedback_action").unwrap_or("");
    if !matches!(action, "like" | "dislike" | "reset_like") {
        return Ok(call.enc.render(
            StatusCode::BAD_REQUEST,
            json!({ "error": "Invalid action." }),
        ));
    }
    let Some(notes) = call.params.get("relevance_human_feedback_notes") else {
        return Ok(call.enc.render(
            StatusCode::BAD_REQUEST,
            json!({ "error": "Missing notes." }),
        ));
    };
    // notes past the column's `varchar(1024)` fail the UPDATE as in Rails (`ValueTooLong`)
    ddb::update_insight_entry_feedback(
        pool,
        entry_id,
        me,
        action == "like",
        action == "dislike",
        notes,
        call.ctx.clock.now_naive(),
    )
    .await?;
    Ok(call.json(json!({})))
}

/// `DiscussionTopicsApiController#migrate_disallow` (`PUT /api/v1/courses/:course_id/discussion_topics/migrate_disallow`).
pub(crate) async fn migrate_disallow(
    call: Call,
    course_raw: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = check_prereqs(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let ctx = match resolve_context(&call, &ContextParam::Course(course_raw)).await? {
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
    let can_read = perm
        .ask(|p| context_can(p, &ctx, Some(UserId(me)), "read"))
        .await?;
    if !can_read {
        return Ok(unauthorized(&call));
    }
    let site_admin_id = crate::site_admin::id(&call.ctx).await?;
    let sa_target = canvas_flags::Target::existing(
        &perm.env,
        canvas_db::feature_flags::ContextRef::Account(site_admin_id),
    )
    .await?;
    if !perm
        .env
        .feature_enabled(&sa_target, "disallow_threaded_replies_fix_alert")
        .await?
    {
        return Ok(call.error(ApiError::NotFound));
    }
    let can_moderate = perm
        .ask(|p| context_can(p, &ctx, Some(UserId(me)), "moderate_forum"))
        .await?;
    if !can_moderate {
        return Ok(unauthorized(&call));
    }
    let pool = call.ctx.app.db.default_pool();
    let count = ddb::migrate_disallow_side_comment_topics(pool, ctx.id(), call.ctx.clock.now_naive()).await?;
    Ok(call.json(json!({ "update_count": count })))
}

/// `DiscussionTopicsApiController#update_discussion_types` (`PUT /api/v1/courses/:course_id/discussion_topics/update_discussion_types`).
pub(crate) async fn update_discussion_types(
    call: Call,
    course_raw: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = check_prereqs(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let ctx = match resolve_context(&call, &ContextParam::Course(course_raw)).await? {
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
    let can_read = perm
        .ask(|p| context_can(p, &ctx, Some(UserId(me)), "read"))
        .await?;
    if !can_read {
        return Ok(unauthorized(&call));
    }
    let site_admin_id = crate::site_admin::id(&call.ctx).await?;
    let sa_target = canvas_flags::Target::existing(
        &perm.env,
        canvas_db::feature_flags::ContextRef::Account(site_admin_id),
    )
    .await?;
    if !perm
        .env
        .feature_enabled(&sa_target, "disallow_threaded_replies_manage")
        .await?
    {
        return Ok(call.error(ApiError::NotFound));
    }
    let can_moderate = perm
        .ask(|p| context_can(p, &ctx, Some(UserId(me)), "moderate_forum"))
        .await?;
    if !can_moderate {
        return Ok(unauthorized(&call));
    }

    // `where(id: threaded)`: each id cast as `where` casts it, `None` matching no row;
    // with the param's `size` (a scalar is a String, `where(id: "5")` and `"5".size`)
    struct IdParam {
        is_array: bool,
        ids: Vec<Option<i64>>,
        size: usize,
    }
    let parse_id_list = |key: &str| -> Result<Option<IdParam>, Fallback> {
        use crate::api::Param;
        fn collect_ids(p: &Param, ids: &mut Vec<Option<i64>>) {
            if let Param::List(items) = p {
                for item in items {
                    collect_ids(item, ids);
                }
            } else {
                ids.push(p.text().and_then(crate::api::find::where_id));
            }
        }
        let Some(value) = call.params.value(key) else { return Ok(None) };
        let size = match value {
            Param::Null => return Ok(None),
            Param::List(items) => items.len(),
            Param::Hash(hash) => hash.len(),
            Param::Str(text) => text.chars().count(),
            Param::Num(n) if n.parse::<i64>().is_ok() => 8,
            _ => return Err(Fallback::no_method_on("size", value)),
        };
        let mut ids = Vec::new();
        collect_ids(value, &mut ids);
        Ok(Some(IdParam { is_array: matches!(value, Param::List(_)), ids, size }))
    };
    let threaded = parse_id_list("threaded")?;
    let not_threaded = parse_id_list("not_threaded")?;
    let present = |p: &Option<IdParam>| p.as_ref().is_some_and(|p| p.is_array && p.size > 0);
    if !present(&threaded) && !present(&not_threaded) {
        return Ok(call.enc.render(
            StatusCode::BAD_REQUEST,
            json!({ "error": "Missing data" }),
        ));
    }
    // Rails calls `threaded.size` and `not_threaded.size` without safe navigation
    let (Some(threaded), Some(not_threaded)) = (threaded, not_threaded) else {
        return Err(Fallback::nil_method("size"));
    };
    let (threaded_size, not_threaded_size) = (threaded.size, not_threaded.size);
    let (threaded_ids, not_threaded_ids) = (threaded.ids, not_threaded.ids);

    let pool = call.ctx.app.db.default_pool();
    let existing: std::collections::HashSet<i64> = ddb::list_side_comment_topic_ids(pool, ctx.id())
        .await?
        .into_iter()
        .collect();
    let mut t_matched = std::collections::HashSet::new();
    for &id in threaded_ids.iter().flatten() {
        if existing.contains(&id) {
            t_matched.insert(id);
        }
    }
    let mut nt_matched = std::collections::HashSet::new();
    for &id in not_threaded_ids.iter().flatten() {
        if existing.contains(&id) {
            nt_matched.insert(id);
        }
    }
    if t_matched.len() != threaded_size
        || nt_matched.len() != not_threaded_size
        || t_matched.len() + nt_matched.len() != existing.len()
    {
        return Ok(call.enc.render(
            StatusCode::BAD_REQUEST,
            json!({ "error": "Invalid data", "count": existing.len() }),
        ));
    }
    let now = call.ctx.clock.now_naive();
    let threaded_ids: Vec<i64> = threaded_ids.into_iter().flatten().collect();
    let not_threaded_ids: Vec<i64> = not_threaded_ids.into_iter().flatten().collect();
    ddb::update_topics_discussion_type(pool, ctx.id(), &threaded_ids, "threaded", now).await?;
    ddb::update_topics_discussion_type(pool, ctx.id(), &not_threaded_ids, "not_threaded", now).await?;
    Ok(call.json(json!({ "success": "true" })))
}
