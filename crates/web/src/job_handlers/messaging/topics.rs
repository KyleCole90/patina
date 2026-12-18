use super::{Call, Env, JobError, R, assets, job_error, record, service_call, streams};
use canvas_db::{
    discussions_store as db, graphql_discussions as discussion, graphql_wave7 as data,
};
use canvas_policy::{coursework_facts::CourseworkScope, files_facts::FilesScope, ids::UserId};
use canvas_web_core::routes::{
    discussions::{self, DiscPerm, ResolvedContext, topic_stream},
    graphql::StreamTimes,
};
use chrono::TimeDelta;
use std::collections::HashSet;

async fn context(
    env: &Env<'_>,
    topic: &discussion::DiscussionTopicFullRow,
) -> Result<ResolvedContext, JobError> {
    let ids = [topic.context_id];
    match topic.context_type.as_str() {
        "Course" => canvas_db::serializer_rows::courses(env.pool, &ids)
            .await?
            .pop()
            .map(ResolvedContext::Course),
        "Group" => db::groups_by_ids(env.pool, &ids)
            .await?
            .pop()
            .map(ResolvedContext::Group),
        _ => None,
    }
    .ok_or_else(|| JobError::not_found("discussion context"))
}

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let class = call.tag.split_once('#').map(|x| x.0).unwrap_or_default();
    let id = record(&call.receiver, class)?;
    let mut created = None;
    let topic_id = if class == "DiscussionEntry" {
        let row:Option<(i64,chrono::NaiveDateTime)>=sqlx::query_as(
            "SELECT discussion_topic_id,created_at FROM discussion_entries WHERE id=$1 AND root_entry_id IS NULL AND workflow_state IS DISTINCT FROM 'deleted'")
            .bind(id).fetch_optional(env.pool).await?;
        let Some((topic_id, posted)) = row else {
            return Ok(());
        };
        created = Some(posted);
        topic_id
    } else {
        id
    };
    let topic = discussion::find_topic(env.pool, topic_id)
        .await?
        .ok_or_else(|| JobError::not_found("DiscussionTopic"))?;
    let ctx = context(env, &topic).await?;
    if matches!(
        call.method.as_str(),
        "partially_clear_stream_items" | "clear_invalid_stream_items"
    ) {
        return clear(env, call, &topic, &ctx).await;
    }
    let mut users = if call.method == "generate_stream_items" {
        assets::recipients(&call.args)?
    } else {
        if created.is_none()
            && (matches!(topic.workflow_state.as_str(), "unpublished" | "deleted")
                || (topic.is_announcement() && topic.workflow_state == "post_delayed")
                || topic
                    .delayed_post_at
                    .or(topic.unlock_at)
                    .is_some_and(|t| t > env.now())
                || topic.cloned_item_id.is_some()
                || (topic.root_topic_id.is_some() && topic.group_category_id.is_some())
                || db::topic_in_unpublished_module(env.pool, topic_id).await?
                || db::topic_locked_by_module(env.pool, topic_id, env.now()).await?)
        {
            return Ok(());
        }
        topic_stream::participants_with_visibility(env.pool, &ctx, &topic, env.now())
            .await
            .map_err(job_error)?
    };
    if created.is_some_and(|t| t > topic.created_at + TimeDelta::weeks(2)) {
        let recent =
            data::recent_entry_author_ids(env.pool, topic_id, env.now() - TimeDelta::weeks(2))
                .await?;
        users.retain(|uid| recent.contains(uid));
    }
    topic_stream::upsert_topic_stream_item_as(
        env.pool,
        &ctx,
        topic_id,
        &users,
        env.now(),
        // The job loads the topic from the database.
        StreamTimes::Loaded,
        None,
    )
    .await
    .map_err(job_error)?;
    streams::invalidate(
        env.local,
        users,
        Some(topic.context_type),
        Some(topic.context_id),
    )
    .await
}

async fn clear(
    env: &Env<'_>,
    call: &Call,
    topic: &discussion::DiscussionTopicFullRow,
    ctx: &ResolvedContext,
) -> Result<(), JobError> {
    let unread_only = call.method == "clear_invalid_stream_items";
    let candidates:Vec<i64>=sqlx::query_scalar(
        "SELECT i.user_id FROM stream_items s JOIN stream_item_instances i ON s.id=i.stream_item_id
         WHERE s.asset_type='DiscussionTopic' AND s.asset_id=$1 AND (NOT $2 OR i.workflow_state='unread') ORDER BY i.id")
        .bind(topic.id).bind(unread_only).fetch_all(env.pool).await?;
    if candidates.is_empty() {
        return Ok(());
    }
    let mut keep: HashSet<i64> = candidates.iter().copied().collect();
    if unread_only {
        let service = service_call(env, topic.root_account_id).await?;
        let mut scope = discussions::context_base_scope(ctx, None);
        scope.users.extend(candidates.iter().copied().map(UserId));
        let cw = CourseworkScope {
            discussion_topics: vec![topic.id],
            ..Default::default()
        };
        let mut permission = DiscPerm::load(&service, &scope, &cw, &FilesScope::default())
            .await
            .map_err(job_error)?;
        keep = permission
            .ask(|p| {
                let Some(dt) = p.facts.coursework.discussion_topics.get(&topic.id) else {
                    return None;
                };
                Some(
                    candidates
                        .iter()
                        .copied()
                        .filter(|uid| p.topic_visible(dt, Some(UserId(*uid))))
                        .collect(),
                )
            })
            .await
            .map_err(job_error)?
            .ok_or_else(|| JobError::not_found("DiscussionTopic"))?;
    } else {
        if matches!(call.keyword("locked_by_module"), Some(R::Bool(true))) {
            let service = service_call(env, topic.root_account_id).await?;
            let unlocked = discussions::unlocked_stream_users(&service, ctx, topic.id, true)
                .await
                .map_err(job_error)?;
            keep.retain(|uid| unlocked.contains(uid));
        }
        if matches!(call.keyword("section_specific"), Some(R::Bool(true))) {
            let sections = if topic.is_section_specific {
                Some(data::topic_section_visibility_ids(env.pool, topic.id).await?)
            } else {
                None
            };
            let members = topic_stream::topic_stream_participants(
                env.pool,
                ctx,
                topic.user_id,
                sections.as_deref(),
                env.now(),
            )
            .await
            .map_err(job_error)?;
            keep.retain(|uid| members.contains(uid));
        }
    }
    let removed: Vec<_> = candidates
        .into_iter()
        .filter(|uid| !keep.contains(uid))
        .collect();
    if removed.is_empty() {
        return Ok(());
    }
    let mut tx = env.pool.begin().await?;
    sqlx::query("DELETE FROM stream_item_instances i USING stream_items s WHERE i.stream_item_id=s.id
        AND s.asset_type='DiscussionTopic' AND s.asset_id=$1 AND i.user_id=ANY($2) AND (NOT $3 OR i.workflow_state='unread')")
        .bind(topic.id).bind(&removed).bind(unread_only).execute(&mut *tx).await?;
    assets::invalidate_removed(
        env,
        call,
        tx,
        removed,
        Some(topic.context_type.clone()),
        Some(topic.context_id),
        true,
    )
    .await
}
