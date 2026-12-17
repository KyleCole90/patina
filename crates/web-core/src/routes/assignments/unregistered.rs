//! The part of `routes::assignments::unregistered` other areas use; the rest is in
//! rust/crates/web-assignments/src/routes/assignments/unregistered.rs.

use canvas_core::yaml::Value as Y;
use canvas_db::assignments_store as store;
use chrono::NaiveDateTime;
use crate::api::Fallback;

/// OutcomesService::Service.settings and enabled_in_context?
pub async fn outcomes_service_settings(pool: &canvas_db::PgPool, root_account_id: i64) -> Result<Option<Y>, Fallback> {
    let Some(raw) = store::account_settings_raw(pool, root_account_id).await? else {
        return Ok(None);
    };
    if !raw.contains("outcomes") {
        return Ok(None);
    }
    let doc = crate::api::raised::yaml(&raw)?;
    let Some(settings) = doc.get("provision").and_then(|p| p.get("outcomes")) else {
        return Ok(None);
    };
    let enabled = ["consumer_key", "jwt_secret", "domain"].iter().all(|key|
        matches!(settings.get(key), Some(Y::Str(s)) if !s.trim().is_empty()));
    Ok(enabled.then(|| settings.clone()))
}

// ---------------------------------------------------------------------------
// 6 & 7. `assignments_api#accessibility_scan` & `#accessibility_queue_scan`
// ---------------------------------------------------------------------------

/// Queue the same assignment scan from the API and Scannable's after_commit.
pub async fn queue_assignment_scan(
    pool: &canvas_db::PgPool,
    asg: &store::AssignmentWriteMeta,
    account_id: i64,
    root_account_id: i64,
    now: NaiveDateTime,
    local: bool,
) -> Result<store::AssignmentA11yScanRow, Fallback> {
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let shard_opt = canvas_jobs::ruby::shard_id_from_default(default_shard);
    let to_gid = |id: i64| canvas_db::shards::global_id(default_shard, id);
    let published = asg.workflow_state == "published";
    let asg_updated_at = store::assignment_updated_at(pool, asg.id).await?;

    let mut tx = pool.begin().await.map_err(Fallback::after_write)?;
    if let Some(existing) = store::find_pending_assignment_a11y_scan(&mut tx, asg.id).await? {
        tx.commit().await?;
        return Ok(existing);
    }
    let scan = store::upsert_assignment_a11y_scan(
        &mut tx,
        asg.context_id,
        root_account_id,
        asg.id,
        asg.title.as_deref(),
        published,
        asg_updated_at,
        "queued",
        now,
    )
    .await?;
    let ivars = vec![(
        canvas_jobs::ruby::RubyValue::Str("resource".into()),
        canvas_jobs::ruby::RubyValue::ActiveRecord {
            class: "Assignment".into(),
            id: asg.id,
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
        singleton: Some(format!(
            "resource_accessibility_scan_{}_assignment",
            to_gid(asg.id)
        )),
        shard_id: shard_opt,
        ..canvas_jobs::ruby::RubyOptions::default()
    };
    canvas_jobs::ruby::enqueue(&mut tx, &job, &opts, now)
        .await
        .map_err(Fallback::after_write)?;
    tx.commit().await?;
    Ok(scan)
}
