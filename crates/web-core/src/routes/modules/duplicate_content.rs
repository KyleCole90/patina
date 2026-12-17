//! The part of `routes::modules::duplicate_content` other areas use; the rest is in
//! rust/crates/web-modules/src/routes/modules/duplicate_content.rs.

use canvas_db::modules_rows as mdb;
use crate::api::{Call, Fallback};

/// `duplicate` with `discussion_topic_for_checkpoints`: the copy saves (version
/// 1, the topic's sync already unpublished it), each checkpoint comes from
/// `DiscussionCheckpointCreatorService` and then saves `duplicate_of` (its
/// version 2), and the copy's own `duplicate_of` save is its version 2.
#[allow(clippy::too_many_arguments)]
pub async fn copy_checkpoints(
    call: &Call,
    course: &mdb::CourseRow,
    src_parent: i64,
    new_parent: i64,
    topic_id: i64,
    required_replies: i32,
    checkpoints: &[mdb::PlainCheckpoint],
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    use crate::routes::assignments::checkpoints::{self as cp, CheckpointInput};
    use canvas_db::assignment_versions as av;
    let pool = call.ctx.app.db.default_pool();
    let _ = src_parent;
    // The parent is saved once to attach the checkpoints and again when
    // the topic syncs its unpublished state to the duplicate.
    crate::routes::assignments::refresh_participation_counts(pool, course.id, 2, now).await?;
    let final_attrs = av::load_attrs(pool, new_parent).await.map_err(Fallback::after_write)?;
    let mut early = final_attrs.clone();
    early.set("duplicate_of_id", canvas_core::yaml::Value::Nil);
    let mut tx = canvas_db::shards::begin_translated(pool, course.id).await?;
    av::insert_version(&mut tx, new_parent, &early.version_yaml(&[]), now).await?;
    tx.commit().await?;
    for c in checkpoints {
        let tag = match c.tag.as_str() {
            "reply_to_topic" => cp::REPLY_TO_TOPIC,
            "reply_to_entry" => cp::REPLY_TO_ENTRY,
            _ => return Err(crate::api::Fallback::AFTER_WRITE),
        };
        // `dates:` is one "everyone" date when the checkpoint has a due date
        let (due_at, unlock_at, lock_at) = if c.due_at.is_some() { (c.due_at, c.unlock_at, c.lock_at) } else { (None, None, None) };
        let input = CheckpointInput {
            tag,
            points_possible: c.points_possible,
            due_at: due_at.map(Into::into),
            unlock_at: unlock_at.map(Into::into),
            lock_at: lock_at.map(Into::into),
            replies_required: required_replies,
            only_visible: false,
            overrides: vec![],
        };
        let sub = cp::create_discussion_checkpoint(
            call,
            course.id,
            course.root_account_id,
            new_parent,
            topic_id,
            required_replies,
            &input,
            now,
        )
        .await.map_err(Fallback::after_write)?;
        mdb::set_assignment_duplicate_of(pool, sub, c.id, now).await?;
        let attrs = av::load_attrs(pool, sub).await.map_err(Fallback::after_write)?;
        let mut tx = canvas_db::shards::begin_translated(pool, course.id).await?;
        av::insert_version(&mut tx, sub, &attrs.version_yaml(&[]), now).await?;
        tx.commit().await?;
    }
    let attrs = av::load_attrs(pool, new_parent).await.map_err(Fallback::after_write)?;
    let mut tx = canvas_db::shards::begin_translated(pool, course.id).await?;
    av::insert_version(&mut tx, new_parent, &attrs.version_yaml(&[]), now).await?;
    tx.commit().await?;
    Ok(())
}
