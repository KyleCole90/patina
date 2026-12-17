//! The part of `routes::discussions::announcements` other areas use; the rest is in
//! rust/crates/web-discussions/src/routes/discussions/announcements.rs.

use canvas_db::discussions_store as ddb;
use canvas_db::feature_flags::ContextRef;
use canvas_flags::{Lookup, Target};
use chrono::NaiveDateTime;
use crate::api::Fallback;

pub async fn topic_checker_enabled(
    env: &canvas_flags::Env<'_>,
    course_id: i64,
    account_id: i64,
) -> Result<(bool, bool), Fallback> {
    let course_target = Target::existing(env, ContextRef::Course(course_id)).await?;
    let account_target = Target::existing(env, ContextRef::Account(account_id)).await?;
    let acct_a11y = env.feature_enabled(&account_target, "a11y_checker").await?;
    let enabled = (acct_a11y
        && env
            .lookup(&course_target, "a11y_checker_eap", Lookup::default())
            .await?
            .is_some()
        && env
            .feature_enabled(&course_target, "a11y_checker_eap")
            .await?)
        || env
            .feature_enabled(&account_target, "a11y_checker_ga1")
            .await?;
    Ok((enabled, acct_a11y))
}

/// Queue the same resource scan from the explicit API and Scannable's after_commit.
pub async fn queue_topic_scan(
    pool: &canvas_db::PgPool,
    topic: &ddb::TopicRow,
    account_id: i64,
    now: NaiveDateTime,
    local: bool,
) -> Result<ddb::A11yScanRow, Fallback> {
    let course_id = topic.context_id;
    let root_account_id = topic.root_account_id;
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let shard_opt = canvas_jobs::ruby::shard_id_from_default(default_shard);
    let to_gid = |id: i64| canvas_db::shards::global_id(default_shard, id);
    let is_ann = topic.is_announcement();
    let class_name = if is_ann { "Announcement" } else { "DiscussionTopic" };
    let slug = if is_ann { "announcement" } else { "discussion_topic" };

    let mut tx = pool.begin().await.map_err(crate::api::raised::db_err)?;
    if let Some(existing) = ddb::find_pending_topic_a11y_scan(&mut tx, topic.id, is_ann).await? {
        tx.commit().await?;
        return Ok(existing);
    }
    let scan = ddb::upsert_topic_a11y_scan(&mut tx, course_id, root_account_id, topic, "queued", now).await?;
    let ivars = vec![(
        canvas_jobs::ruby::RubyValue::Str("resource".into()),
        canvas_jobs::ruby::RubyValue::ActiveRecord {
            class: class_name.into(),
            id: topic.id,
        },
    )];
    let job = canvas_jobs::ruby::RubyJob::PerformableMethod(
        canvas_jobs::ruby::PerformableMethod::on_object(
            "Accessibility::ResourceScannerService",
            ivars,
            "scan_resource",
        )
        .sender(if local { canvas_jobs::ruby::Sender::SelfObject } else { canvas_jobs::ruby::Sender::Bypass })
        .kwarg(
            "scan",
            canvas_jobs::ruby::RubyValue::ActiveRecord {
                class: "AccessibilityResourceScan".into(),
                id: scan.id,
            },
        ),
    );
    let opts = canvas_jobs::ruby::RubyOptions {
        priority: canvas_jobs::queue::priority::LOW,
        strand: canvas_jobs::queue::Strand::N(
            "resource_accessibility_scan".into(),
            Some(to_gid(account_id).to_string()),
        ),
        singleton: Some(format!("resource_accessibility_scan_{}_{slug}", to_gid(topic.id))),
        shard_id: shard_opt,
        ..canvas_jobs::ruby::RubyOptions::default()
    };
    canvas_jobs::ruby::enqueue(&mut tx, &job, &opts, now)
        .await
        .map_err(Fallback::after_write)?;
    tx.commit().await?;
    Ok(scan)
}
