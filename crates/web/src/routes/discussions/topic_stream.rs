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

/// The topic duplicate path, which has no broadcast plan.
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
    topic_active_participants(pool, ctx, author, section_ids, now).await
}

/// `DiscussionTopic#participants` plus the course instructors for a group.
/// Only courses filter participants by section.
pub(super) async fn topic_stream_participants(
    pool: &canvas_db::PgPool,
    ctx: &ResolvedContext,
    author: Option<i64>,
    section_ids: Option<&[i64]>,
    now: chrono::NaiveDateTime,
) -> Result<Vec<i64>, Fallback> {
    let mut users = match ctx {
        ResolvedContext::Course(c) => {
            let base = gw7::active_course_participant_ids(pool, c.id, now).await?;
            match section_ids {
                Some(sids) => gw10::filter_users_with_section_visibility(pool, c.id, sids, &base).await?,
                None => base,
            }
        }
        ResolvedContext::Group(g) => {
            let cid = (g.context_type == "Course").then_some(g.context_id);
            gw7::active_group_participant_ids(pool, g.id, cid, now).await?
        }
    };
    users.extend(author);
    users.sort_unstable();
    users.dedup();
    Ok(users)
}

/// An unpublished course's topic is `visible_to_admins_only?`.
pub(crate) async fn topic_active_participants(
    pool: &canvas_db::PgPool,
    ctx: &ResolvedContext,
    author: i64,
    section_ids: Option<&[i64]>,
    now: chrono::NaiveDateTime,
) -> Result<Vec<i64>, Fallback> {
    if let ResolvedContext::Course(c) = ctx {
        if c.workflow_state != "available" {
            return Ok(canvas_db::assignments_submittable::course_participating_admin_ids(pool, c.id).await?);
        }
    }
    topic_stream_participants(pool, ctx, Some(author), section_ids, now).await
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

pub(crate) async fn participants_with_visibility(
    pool: &canvas_db::PgPool,
    ctx: &ResolvedContext,
    topic: &gdisc::DiscussionTopicFullRow,
    now: chrono::NaiveDateTime,
) -> Result<Vec<i64>, Fallback> {
    let course_id = super::module_action::context_course_id(ctx);
    let admins_only = matches!(ctx, ResolvedContext::Course(c) if c.workflow_state != "available"
        || topic.workflow_state == "unpublished"
        || topic.delayed_post_at.is_some_and(|d| d > now)
        || topic.lock_at.is_some_and(|d| d < now));
    let mut users = if let (true, Some(cid)) = (admins_only, course_id) {
        canvas_db::assignments_submittable::course_participating_admin_ids(pool, cid).await?
    } else {
        let sections = if topic.is_section_specific {
            Some(gw7::topic_section_visibility_ids(pool, topic.id).await?)
        } else {
            None
        };
        topic_stream_participants(pool, ctx, topic.user_id, sections.as_deref(), now).await?
    };
    if let Some(cid) = course_id.filter(|_| !admins_only) {
        let overrides = gw7::has_active_overrides_for_topic(pool, topic.id).await?;
        if overrides || topic.assignment_id.is_some() {
            let mut visible = canvas_db::assignments_submittable::course_participating_admin_ids(pool, cid).await?;
            if let Some(aid) = topic.assignment_id {
                for &uid in &users {
                    if !visible.contains(&uid)
                        && canvas_db::modules_rows::visible_assignment_ids_for_students(pool, cid, &[uid]).await?.contains(&aid)
                    {
                        visible.push(uid);
                    }
                }
            }
            if overrides {
                visible.extend(gw7::topic_override_visible_user_ids(pool, topic.id, cid).await?);
            }
            users.retain(|uid| visible.contains(uid));
        }
    }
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
    update: Option<&crate::api::Params>,
) -> Result<(), Fallback> {
    if recips.is_empty() {
        return Ok(());
    }
    let mut topic = gdisc::find_topic(pool, topic_id).await?.ok_or(Fallback::AFTER_WRITE)?;
    // The model still holds end_of_day at nanosecond precision while
    // PostgreSQL stores the topic's dates at microsecond precision.
    if update.is_some_and(|p| p.has("lock_at")) {
        use chrono::Timelike;
        if let Some(lock) = topic.lock_at.filter(|t| t.nanosecond() == 999_999_000) {
            topic.lock_at = lock.with_nanosecond(999_999_999);
        }
    }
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
        update,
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
