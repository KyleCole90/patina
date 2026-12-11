//! `DiscussionTopic#send_items_to_stream` for a topic that becomes visible: the
//! `StreamItem` and its instances, as the GraphQL `CreateDiscussionTopic` port writes them.

use canvas_db::graphql_discussions as gdisc;
use canvas_db::graphql_wave7 as gw7;
use canvas_db::graphql_wave10 as gw10;

use super::ResolvedContext;
use crate::api::Fallback;

/// Notifications whose `BroadcastPolicy` a new or published topic would dispatch.
const TOPIC_NOTIFICATIONS: &[&str] = &["New Discussion Topic", "New Announcement", "Announcement Created By You"];

/// Whether creating or publishing a topic would dispatch notifications.
pub(crate) async fn topic_notifications_exist(pool: &canvas_db::PgPool) -> Result<bool, Fallback> {
    Ok(gw7::has_any_notification(pool, TOPIC_NOTIFICATIONS).await?)
}

/// `stream_item_recipients` for a topic in `ctx` (author included), or a fallback when
/// Rails would broadcast or the context isn't active.
pub(crate) async fn topic_stream_recipients(
    pool: &canvas_db::PgPool,
    ctx: &ResolvedContext,
    author: i64,
    section_ids: Option<&[i64]>,
    now: chrono::NaiveDateTime,
) -> Result<Vec<i64>, Fallback> {
    if gw7::has_any_notification(pool, TOPIC_NOTIFICATIONS).await? {
        return Err(Fallback("discussion_topic broadcast notification"));
    }
    topic_stream_participants(pool, ctx, author, section_ids, now).await
}

/// [`topic_stream_recipients`] for a caller that plans the topic's broadcast itself.
pub(crate) async fn topic_stream_participants(
    pool: &canvas_db::PgPool,
    ctx: &ResolvedContext,
    author: i64,
    section_ids: Option<&[i64]>,
    now: chrono::NaiveDateTime,
) -> Result<Vec<i64>, Fallback> {
    let mut recips = match ctx {
        ResolvedContext::Course(c) => {
            let course = gdisc::find_course_meta(pool, c.id).await?.ok_or(Fallback("discussion_topic stream course"))?;
            if course.workflow_state != "available" || course.conclude_at.is_some_and(|d| d < now) {
                return Err(Fallback("discussion_topic inactive course stream"));
            }
            let base = gw7::active_course_participant_ids(pool, c.id, now).await?;
            match section_ids {
                Some(sids) => gw10::filter_users_with_section_visibility(pool, c.id, sids, &base).await?,
                None => base,
            }
        }
        ResolvedContext::Group(g) => {
            if section_ids.is_some() {
                return Err(Fallback("discussion_topic specific_sections in group"));
            }
            let group = gdisc::find_group_context(pool, g.id).await?.ok_or(Fallback("discussion_topic stream group"))?;
            if group.workflow_state != "available" {
                return Err(Fallback("discussion_topic inactive group stream"));
            }
            let course = if group.context_type == "Course" {
                gdisc::find_course_meta(pool, group.context_id).await?
            } else {
                None
            };
            if let Some(c) = &course {
                if c.workflow_state != "available" || c.conclude_at.is_some_and(|d| d < now) {
                    return Err(Fallback("discussion_topic inactive course stream"));
                }
            }
            gw7::active_group_participant_ids(pool, g.id, course.as_ref().map(|c| c.id), now).await?
        }
    };
    recips.push(author);
    recips.sort_unstable();
    recips.dedup();
    Ok(recips)
}

/// `active_participants_include_tas_and_teachers` for an ungraded topic: an
/// unpublished course's topic is `visible_to_admins_only?`, so only its
/// `participating_admins` get it; otherwise [`topic_stream_participants`].
pub(crate) async fn topic_active_participants(
    pool: &canvas_db::PgPool,
    ctx: &ResolvedContext,
    author: i64,
    section_ids: Option<&[i64]>,
    now: chrono::NaiveDateTime,
) -> Result<Vec<i64>, Fallback> {
    if let ResolvedContext::Course(c) = ctx {
        if !canvas_db::notify_store::course_available(pool, c.id).await? {
            return Ok(canvas_db::assignments_submittable::course_participating_admin_ids(pool, c.id).await?);
        }
    }
    topic_stream_participants(pool, ctx, author, section_ids, now).await
}

/// Writes the topic's `StreamItem` (with its latest root entries) for `recips`.
pub(crate) async fn upsert_topic_stream_item(
    pool: &canvas_db::PgPool,
    ctx: &ResolvedContext,
    topic_id: i64,
    recips: &[i64],
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    upsert_topic_stream_item_as(pool, ctx, topic_id, recips, now, crate::routes::graphql::StreamTimes::Plain, false).await
}

/// How a REST save leaves the topic it streams: just saved in `Time.zone`
/// (`StreamTimes::Fresh`), and for an update with the attributes it read
/// before the save listed first (`updated`).
pub(crate) async fn upsert_topic_stream_item_as(
    pool: &canvas_db::PgPool,
    ctx: &ResolvedContext,
    topic_id: i64,
    recips: &[i64],
    now: chrono::NaiveDateTime,
    times: crate::routes::graphql::StreamTimes<'_>,
    updated: bool,
) -> Result<(), Fallback> {
    if recips.is_empty() {
        return Ok(());
    }
    let topic = gdisc::find_topic(pool, topic_id).await?.ok_or(Fallback("discussion_topic stream topic row"))?;
    let Some(extra) = gw7::stream_topic_extra(pool, topic_id).await? else {
        return Ok(());
    };
    let short_name = match ctx {
        // `context.short_name`: a course's `course_code`
        ResolvedContext::Course(c) => canvas_db::discussions_store::course_code(pool, c.id).await?,
        ResolvedContext::Group(g) => gdisc::find_group_context(pool, g.id).await?.and_then(|g| g.name),
    };
    let can_see = if topic.require_initial_post {
        let cid = matches!(ctx, ResolvedContext::Course(_)).then_some(topic.context_id);
        Some(gw7::topic_user_ids_who_have_posted_and_admins(pool, topic_id, cid).await?)
    } else {
        None
    };
    let (total, latest) = gw7::latest_root_entries_for_stream(pool, topic_id, 3).await?;
    let att = match topic.attachment_id {
        Some(a) => gw7::topic_attachment_summary(pool, a).await?,
        None => None,
    };
    let yaml = crate::routes::graphql::build_topic_stream_item_yaml_keyed(
        &topic,
        &extra,
        total,
        &latest,
        short_name.as_deref().unwrap_or(""),
        can_see.as_deref(),
        att.as_ref().map(|(id, name)| (*id, name.as_deref())),
        times,
        updated,
    );
    let read_states = gw7::topic_participant_read_states(pool, topic_id, recips).await?;
    gw7::upsert_discussion_topic_stream_item(
        pool,
        topic_id,
        &topic.context_type,
        topic.context_id,
        &yaml,
        recips,
        &read_states,
        now,
    )
    .await?;
    Ok(())
}
