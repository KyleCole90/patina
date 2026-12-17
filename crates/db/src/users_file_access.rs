//! `AssetUserAccess.log(user, context, ...)` for files. The attachment
//! determines the stored context, while membership comes from the request.

use chrono::{Datelike, NaiveDateTime};
use sqlx::PgPool;

use crate::files_store::AttachmentRow;

/// A first view always creates the access. With the log plugin, a pure
/// view increment goes to the current UTC weekday's partition instead.
// write-safety: deferred until Rust answers (`asset_access::after_answer`)
pub async fn log_file_access(
    pool: &PgPool,
    user_id: i64,
    att: &AttachmentRow,
    membership: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    // AssetUserAccess.get_correct_context and Context::CONTEXT_TYPES
    let (
        Some(context_id),
        Some(kind @ ("Account" | "Course" | "CourseSection" | "User" | "Group")),
    ) = (att.context_id, att.context_type.as_deref())
    else {
        return Ok(());
    };
    let pool = pool.clone();
    let kind = kind.to_owned();
    let membership = membership.map(str::to_owned);
    let code = crate::asset_access::local_asset_code(&format!("attachment_{}", att.id));
    let display_name = att.display_name.clone();
    let root = att.root_account_id.unwrap_or(0);
    crate::asset_access::after_answer(async move {
        let existing: Option<(i64, Option<f64>, bool)> = sqlx::query_as(
            "SELECT id, view_score, (asset_category IS NOT NULL AND asset_group_code IS NOT NULL
                    AND (membership_type IS NOT NULL OR $5::text IS NULL)
                    AND root_account_id IS NOT NULL AND display_name IS NOT DISTINCT FROM $6
                    AND COALESCE(action_level IN ('view', 'participate'), false))
             FROM asset_user_accesses
             WHERE user_id = $1 AND asset_code = $2 AND context_id = $3 AND context_type = $4
             ORDER BY id LIMIT 1",
        )
        .bind(user_id)
        .bind(&code)
        .bind(context_id)
        .bind(&kind)
        .bind(&membership)
        .bind(&display_name)
        .fetch_optional(&pool)
        .await?;
        let id = if let Some((id, score, only_view)) = existing {
            let old = score.unwrap_or(0.0);
            let next = old + 1.0;
            if only_view && next - old == 1.0 && use_log(&pool).await? {
                let day = now.weekday().num_days_from_sunday();
                { let mut scope = crate::shards::WriteScope::for_parent(&pool, 0).await?; let __r = sqlx::query(&format!(
                    "INSERT INTO aua_logs_{day} (asset_user_access_id, created_at) VALUES ($1, $2)"
                ))
                .bind(id)
                .bind(now)
                .execute(&mut *scope.tx)
                .await?; scope.tx.commit().await?; __r };
            } else {
                { let mut scope = crate::shards::WriteScope::for_parent(&pool, 0).await?; let __r = sqlx::query(
                    "UPDATE asset_user_accesses SET view_score = $2, last_access = $3, updated_at = $3,
                         action_level = CASE WHEN action_level = 'participate' THEN action_level ELSE 'view' END,
                         membership_type = COALESCE(membership_type, $4), display_name = $5,
                         root_account_id = COALESCE(root_account_id, $6), asset_category = COALESCE(asset_category, 'files'),
                         asset_group_code = COALESCE(asset_group_code, 'files') WHERE id = $1",
                )
                .bind(id)
                .bind(next)
                .bind(now)
                .bind(&membership)
                .bind(&display_name)
                .bind(root)
                .execute(&mut *scope.tx)
                .await?; scope.tx.commit().await?; __r };
            }
            id
        } else {
            { let mut scope = crate::shards::WriteScope::for_parent(&pool, 0).await?; let __raw = sqlx::query_scalar::<_, i64>(
                "INSERT INTO asset_user_accesses
                    (asset_code, asset_group_code, user_id, context_id, context_type, last_access, created_at, updated_at,
                     asset_category, view_score, action_level, display_name, membership_type, root_account_id)
                 VALUES ($1, 'files', $2, $3, $4, $5, $5, $5, 'files', 1.0, 'view', $6, $7, $8) RETURNING id",
            )
            .bind(&code)
            .bind(scope.stored(user_id)?)
            .bind(context_id)
            .bind(&kind)
            .bind(now)
            .bind(display_name)
            .bind(membership)
            .bind(root)
            .fetch_one(&mut *scope.tx)
            .await?; let __r = scope.returned(__raw)?; scope.tx.commit().await?; __r }
        };
        crate::asset_access::record(id, false);
        Ok(())
    }).await
}

async fn use_log(pool: &PgPool) -> Result<bool, sqlx::Error> {
    let Some((Some(raw), disabled)) =
        crate::settings::plugin_setting(pool, "asset_user_access_logs").await?
    else {
        return Ok(false);
    };
    Ok(disabled != Some(true)
        && canvas_core::yaml::decode(&raw)
            .is_ok_and(|s| s.get("write_path").and_then(|v| v.as_str()) == Some("log")))
}
