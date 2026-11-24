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
    let (_ctx, topic) = match load_readable_topic(&call, &ctx_param, &topic_raw, me).await? {
        Ok(pair) => pair,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    if new_state == "read" && ddb::has_context_module_tag(pool, topic.id, topic.assignment_id).await? {
        return Err(Fallback("mark_topic_read context_module_action"));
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
    if !perm
        .ask(|p| context_can(p, &ctx, Some(UserId(me)), "read"))
        .await?
    {
        return Ok(unauthorized(&call));
    }
    Err(Fallback("mark_all_topic_read batch"))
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
    if new_state == "read" && ddb::has_context_module_tag(pool, topic.id, topic.assignment_id).await? {
        return Err(Fallback("mark_all_read context_module_action"));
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

    // Check `user_can_access_insights?` — relies on feature flag & permissions; if an insight
    // row exists in terminal state, `needs_processing?` computes `PromptPresenter` SHA-256 hashes.
    let pool = call.ctx.app.db.default_pool();
    let Some(ins) = ddb::latest_insight(pool, topic.id).await? else {
        // Need exact `user_can_access_insights?` check; fallback to Rails for 2 reqs.
        return Err(Fallback("discussion_topic#insight user_can_access_insights"));
    };
    let _ = ins;
    Err(Fallback("discussion_topic#insight PromptPresenter"))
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
    Err(Fallback("discussion_topic#insight_entries"))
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
    let (_ctx, _topic) = match load_readable_topic(&call, &ctx_param, &topic_raw, me).await? {
        Ok(pair) => pair,
        Err(res) => return Ok(res),
    };
    // MessageableUser::Calculator (4 requests total)
    Err(Fallback("MessageableUser::Calculator"))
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
    Err(Fallback("discussion_topic#find_or_create_summary LLM call"))
}
