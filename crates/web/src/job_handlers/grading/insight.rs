//! DiscussionTopicInsight#generate updates the insight on every attempt.
use super::{Call, Env, JobError, R};

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let R::ActiveRecord { id, .. } = &call.receiver else {
        return Err(JobError::new("Expected insight"));
    };
    let (topic, root, course): (i64, i64, i64) = sqlx::query_as(
        "UPDATE discussion_topic_insights i
       SET workflow_state='in_progress',updated_at=$2 FROM discussion_topics d
       WHERE i.id=$1 AND d.id=i.discussion_topic_id RETURNING d.id,i.root_account_id,d.context_id",
    )
    .bind(id)
    .bind(env.now())
    .fetch_optional(env.pool)
    .await?
    .ok_or_else(|| JobError::not_found("DiscussionTopicInsight"))?;
    let result = canvas_web_discussions::routes::discussions::generate_insights(
        env.pool,
        env.local,
        *id,
        topic,
        course,
        root,
        env.now(),
    )
    .await;
    sqlx::query("UPDATE discussion_topic_insights SET workflow_state=$2,updated_at=$3 WHERE id=$1")
        .bind(id)
        .bind(if result.is_ok() {
            "completed"
        } else {
            "failed"
        })
        .bind(env.now())
        .execute(env.pool)
        .await?;
    result.map_err(JobError::new)
}
