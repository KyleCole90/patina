//! `DiscussionTopic#send_items_to_stream` for a topic that becomes visible: the
//! `StreamItem` and its instances, as the GraphQL `CreateDiscussionTopic` port writes them.

pub use canvas_web_core::routes::discussions::topic_stream::*;
use canvas_db::graphql_discussions as gdisc;
use canvas_db::graphql_wave7 as gw7;

use super::ResolvedContext;
use crate::api::Fallback;

/// Notifications whose `BroadcastPolicy` a new or published topic would dispatch.
const TOPIC_NOTIFICATIONS: &[&str] = &["New Discussion Topic", "New Announcement", "Announcement Created By You"];

/// Whether creating or publishing a topic would dispatch notifications.
pub(crate) async fn topic_notifications_exist(pool: &canvas_db::PgPool) -> Result<bool, Fallback> {
    Ok(gw7::has_any_notification(pool, TOPIC_NOTIFICATIONS).await?)
}

/// `DiscussionEntry.on_create_send_to_streams` calls
/// `active_participants_with_visibility` after the new entry is saved.
/// Plan before writing, including the pending author in the recent posters.
pub(super) async fn entry_recipients(
    pool: &canvas_db::PgPool,
    ctx: &ResolvedContext,
    topic: &gdisc::DiscussionTopicFullRow,
    author: i64,
    now: chrono::NaiveDateTime,
) -> Result<Vec<i64>, Fallback> {
    let mut users = participants_with_visibility(pool, ctx, topic, now).await?;
    let since = now - chrono::Duration::days(14);
    if topic.created_at < since {
        let recent = gw7::recent_entry_author_ids(pool, topic.id, since).await?;
        users.retain(|uid| *uid == author || recent.contains(uid));
    }
    users.sort_unstable();
    users.dedup();
    Ok(users)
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
