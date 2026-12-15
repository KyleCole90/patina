//! The part of `routes::graphql::ops_wave10` other areas use; the rest is in
//! rust/crates/web-graphql/src/routes/graphql/ops_wave10.rs.

use canvas_core::yaml;
use canvas_db::graphql_discussions as gdisc;
use canvas_db::graphql_wave7 as gw7;
use canvas_db::graphql_wave10 as gw10;
use chrono::NaiveDateTime;
use super::ops_wave7::build_topic_stream_item_yaml_ext;

/// `StreamItem#regenerate!` on a topic's stream item, if it has one: the data
/// rebuilt from the topic as it now reads (`SendToStream#clear_stream_items_on_destroy`
/// for an entry's soft delete).
pub async fn regenerate_topic_stream_item(
    pool: &canvas_db::PgPool,
    topic_id: i64,
    short_name: &str,
    times: crate::routes::graphql::StreamTimes<'_>,
    now: NaiveDateTime,
) -> Result<(), canvas_db::Error> {
    if !gw10::topic_has_stream_item(pool, topic_id).await? {
        return Ok(());
    }
    let (Some(topic), Some(extra)) = (gdisc::find_topic(pool, topic_id).await?, gw7::stream_topic_extra(pool, topic_id).await?) else {
        return Ok(());
    };
    let (total_root, latest) = gw7::latest_root_entries_for_stream(pool, topic_id, 3).await?;
    let user_ids_can_see = if topic.require_initial_post {
        let cid = (topic.context_type == "Course").then_some(topic.context_id);
        Some(gw7::topic_user_ids_who_have_posted_and_admins(pool, topic_id, cid).await?)
    } else {
        None
    };
    let att_pair = match topic.attachment_id {
        Some(aid) => gdisc::attachments_by_ids(pool, &[aid]).await?.remove(&aid).map(|a| (a.id, a.display_name)),
        None => None,
    };
    let yaml = build_topic_stream_item_yaml_ext(
        &topic,
        &extra,
        total_root,
        &latest,
        short_name,
        user_ids_can_see.as_deref(),
        att_pair.as_ref().map(|(id, name)| (*id, name.as_deref())),
        times,
    );
    gw10::update_topic_stream_item_data(pool, topic_id, &yaml, now).await
}
