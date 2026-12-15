//! The part of `routes::graphql::ops_discussions` other areas use; the rest is in
//! rust/crates/web-graphql/src/routes/graphql/ops_discussions.rs.

use super::raised::db_err;

use canvas_db::graphql_discussions as ddb;

use crate::api::Fallback;

/// Evaluates `DiscussionTopic#subscription_hold(user, session).present?`.
pub async fn compute_subscription_hold(
    pool: &canvas_db::PgPool,
    topic: &ddb::DiscussionTopicFullRow,
    user_id: i64,
    initial_post_required: bool,
) -> Result<bool, Fallback> {
    if initial_post_required {
        return Ok(true);
    }
    if topic.is_root_topic() {
        let ct = ddb::child_topic_for_user(pool, topic.id, user_id)
            .await
            .map_err(db_err)?;
        if ct.is_none() {
            return Ok(true);
        }
    }
    if topic.context_type == "Group" {
        let member = ddb::user_is_group_member(pool, topic.context_id, user_id)
            .await
            .map_err(db_err)?;
        if !member {
            return Ok(true);
        }
    }
    Ok(false)
}
