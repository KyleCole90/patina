//! The part of `routes::discussions::entry_create` other areas use; the rest is in
//! rust/crates/web-discussions/src/routes/discussions/entry_create.rs.

use chrono::NaiveDateTime;
use canvas_db::graphql_discussions as gdisc;
use canvas_db::graphql_wave7 as gw7;
use canvas_db::graphql_w12_writes as gw12;
use crate::api::Fallback;

/// `ensure_submission`'s checkpoint branch, before the entry is written: which
/// checkpoints this entry makes due (`reply_to_topic` on a first top-level
/// entry, `reply_to_entry` once there are enough replies), split into new
/// submissions and existing ones.
#[allow(clippy::too_many_arguments)]
pub async fn plan_checkpoint_submissions(
    pool: &canvas_db::PgPool,
    user_id: i64,
    topic: &gdisc::DiscussionTopicFullRow,
    submission_topic_id: i64,
    course_id: i64,
    parent_id: i64,
    top_level: bool,
    now: NaiveDateTime,
    submits: &mut Vec<(i64, NaiveDateTime, Option<NaiveDateTime>)>,
    existing: &mut Vec<(i64, Option<String>)>,
) -> Result<(), Fallback> {
    plan_checkpoints(pool, user_id, topic, submission_topic_id, course_id, parent_id,
        Some((top_level, now)), submits, existing).await
}

/// A deferred action sees the saved entry already included in the query.
pub async fn plan_checkpoints(
    pool: &canvas_db::PgPool,
    user_id: i64,
    topic: &gdisc::DiscussionTopicFullRow,
    submission_topic_id: i64,
    course_id: i64,
    parent_id: i64,
    pending: Option<(bool, NaiveDateTime)>,
    submits: &mut Vec<(i64, NaiveDateTime, Option<NaiveDateTime>)>,
    existing: &mut Vec<(i64, Option<String>)>,
) -> Result<(), Fallback> {
    use crate::api::raised::db_err;
    let (top_min, replies, reply_min) =
        gw7::user_entry_checkpoint_stats(pool, submission_topic_id, user_id)
            .await
            .map_err(db_err)?;
    let (top_min, replies, reply_min) = match pending.filter(|_| submission_topic_id == topic.id) {
        None => (top_min, replies, reply_min),
        Some((true, now)) => (top_min.or(Some(now)), replies, reply_min),
        Some((false, now)) => (top_min, replies + 1, reply_min.or(Some(now))),
    };
    for cp in gw12::ordered_checkpoints(pool, parent_id).await.map_err(db_err)? {
        let at = match cp.sub_assignment_tag.as_deref() {
            Some("reply_to_topic") => top_min,
            Some("reply_to_entry") => {
                (replies > 0 && replies >= i64::from(topic.reply_to_entry_required_count))
                    .then_some(reply_min)
                    .flatten()
            }
            _ => continue,
        };
        let Some(at) = at else { continue };
        let cp_diff = cp.only_visible_to_overrides
            || gw7::has_active_overrides_for_assignment(pool, cp.id)
                .await
                .map_err(db_err)?;
        if cp_diff
            && !canvas_db::modules_rows::visible_assignment_ids_for_students(pool, course_id, &[user_id])
                .await
                .map_err(db_err)?
                .contains(&cp.id)
        {
            continue;
        }
        match gw7::find_active_submission_for_user(pool, cp.id, user_id).await.map_err(db_err)? {
            Some((sub_id, Some(st), ws, att_ids)) if st == "discussion_topic" && ws != "unsubmitted" => {
                existing.push((sub_id, att_ids));
            }
            _ => {
                let eff_due = if cp_diff {
                    gw7::submission_cached_due_date(pool, cp.id, user_id)
                        .await
                        .map_err(db_err)?
                        .flatten()
                } else {
                    None
                };
                submits.push((cp.id, at, eff_due));
            }
        }
    }
    Ok(())
}

/// `DiscussionEntry` `after_save :update_materialized_view` (as `CreateDiscussionEntry` enqueues it).
pub async fn enqueue_create_materialized_view(
    pool: &canvas_db::PgPool,
    topic_id: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    // MaterializedView.for creates the row before scheduling the job.
    if canvas_db::discussions_store::find_materialized_view(pool, topic_id)
        .await
        .map_err(Fallback::after_write)?
        .is_none() {
        canvas_db::discussions_store::create_materialized_view_row(pool, topic_id, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    super::entries::enqueue_materialized_view_update(pool, topic_id, canvas_jobs::ruby::Sender::Other, now)
        .await
        .map_err(Fallback::after_write)
}
