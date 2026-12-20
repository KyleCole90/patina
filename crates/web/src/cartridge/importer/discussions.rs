use super::*;
use canvas_web_core::routes::{
    calendar::tz::CalTz,
    discussions::{ResolvedContext, topic_stream},
    graphql::StreamTimes,
};

pub(super) async fn saved_topic(
    pool: &PgPool,
    state: &ImportState,
    id: i64,
    created: bool,
) -> Result<(), JobError> {
    let now = state.now;
    if created {
        // DiscussionTopic#create_materialized_view generates an empty tree synchronously.
        sqlx::query(
            "INSERT INTO discussion_topic_materialized_views
             (discussion_topic_id, json_structure, generation_started_at, created_at, updated_at)
             VALUES ($1, '[]', $2, $2, $2)",
        )
        .bind(id)
        .bind(now)
        .execute(pool)
        .await?;
    }
    let topic = canvas_db::graphql_discussions::find_topic(pool, id)
        .await?
        .ok_or(sqlx::Error::RowNotFound)?;
    if topic.workflow_state != "active"
        || topic.delayed_post_at.is_some_and(|date| date > now)
        || topic.cloned_item_id.is_some()
        || (topic.root_topic_id.is_some() && topic.group_category_id.is_some())
        || canvas_db::discussions_store::topic_in_unpublished_module(pool, id).await?
        || canvas_db::discussions_store::topic_locked_by_module(pool, id, now).await?
    {
        return Ok(());
    }
    let course = canvas_db::serializer_rows::courses(pool, &[state.context_id])
        .await?
        .pop()
        .ok_or(sqlx::Error::RowNotFound)?;
    let ctx = ResolvedContext::Course(course);
    let users = topic_stream::participants_with_visibility(pool, &ctx, &topic, now)
        .await
        .map_err(|e| JobError::new(e.0))?;
    if topic.is_announcement() {
        canvas_db::discussions_store::sync_announcement_participants(
            pool,
            id,
            state.root_account_id,
            &users,
            false,
            now,
        )
        .await?;
    }
    let zone = CalTz::utc();
    let times = if created {
        StreamTimes::Fresh(&zone)
    } else {
        StreamTimes::Regenerated(&zone)
    };
    topic_stream::upsert_topic_stream_item_as(pool, &ctx, id, &users, now, times, None)
        .await
        .map_err(|e| JobError::new(e.0))
}

pub(super) async fn assignment_created(
    pool: &PgPool,
    state: &ImportState,
    id: i64,
    data: &V,
) -> Result<(), JobError> {
    let manual = match data.pointer("/post_policy/post_manually").and_then(V::as_bool) {
        Some(value) => value,
        None => assignments_store::course_post_policy_manual(pool, state.context_id).await?,
    };
    assignments_store::ensure_assignment_post_policy(pool, state.context_id, id, manual, state.now).await?;
    let mut tx = pool.begin().await?;
    let attrs = assignment_versions::load_row_attrs(&mut tx, "assignments", id)
        .await
        .map_err(|e| JobError::new(format!("{e:?}")))?;
    assignment_versions::insert_version(&mut tx, id, &attrs.new_record_version_yaml(), state.now).await?;
    tx.commit().await?;
    Ok(())
}

pub(super) async fn version_changes(
    pool: &PgPool,
    state: &ImportState,
    id: i64,
    leading: &[&str],
) -> Result<(), JobError> {
    let attrs = assignment_versions::load_attrs(pool, id)
        .await
        .map_err(|e| JobError::new(format!("{e:?}")))?;
    assignment_versions::insert_version_now(pool, id, &attrs.version_yaml(leading), state.now).await?;
    Ok(())
}
