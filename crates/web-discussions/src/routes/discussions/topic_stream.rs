//! `DiscussionTopic#send_items_to_stream` for a topic that becomes visible: the
//! `StreamItem` and its instances, as the GraphQL `CreateDiscussionTopic` port writes them.

pub use canvas_web_core::routes::discussions::topic_stream::*;
use canvas_db::graphql_wave7 as gw7;

use super::ResolvedContext;
use crate::api::Fallback;

/// Notifications whose `BroadcastPolicy` a new or published topic would dispatch.
const TOPIC_NOTIFICATIONS: &[&str] = &["New Discussion Topic", "New Announcement", "Announcement Created By You"];

/// Whether creating or publishing a topic would dispatch notifications.
pub(crate) async fn topic_notifications_exist(pool: &canvas_db::PgPool) -> Result<bool, Fallback> {
    Ok(gw7::has_any_notification(pool, TOPIC_NOTIFICATIONS).await?)
}

/// Writes the topic's `StreamItem` (with its latest root entries) for `recips`.
pub(crate) async fn upsert_topic_stream_item(
    pool: &canvas_db::PgPool,
    ctx: &ResolvedContext,
    topic_id: i64,
    recips: &[i64],
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    upsert_topic_stream_item_as(pool, ctx, topic_id, recips, now, crate::routes::graphql::StreamTimes::Plain, None).await
}
