//! `AssetUserAccess.log` for a user viewing a file in their own files
//! (`log_asset_access(attachment, "files", "files")` with the user as context).

use chrono::NaiveDateTime;
use sqlx::PgPool;

/// One row per `(user, attachment_<id>, user context)`: a first view inserts
/// it, a later one bumps `view_score` and `last_access`.
// write-safety: deferred until Rust answers (`asset_access::after_answer`)
pub async fn log_user_file_access(
    pool: &PgPool,
    user_id: i64,
    attachment_id: i64,
    display_name: Option<&str>,
    root_account_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let pool = pool.clone();
    let display_name = display_name.map(str::to_owned);
    crate::asset_access::after_answer(async move {
        let pool = &pool;
        let display_name = display_name.as_deref();
        let code = format!("attachment_{attachment_id}");
        let existing: Option<(i64, Option<f64>)> = sqlx::query_as(
            "SELECT id, view_score FROM public.asset_user_accesses
             WHERE user_id = $1 AND asset_code = $2 AND context_id = $1 AND context_type = 'User'
             ORDER BY id LIMIT 1",
        )
        .bind(user_id)
        .bind(&code)
        .fetch_optional(pool)
        .await?;
        if let Some((id, view_score)) = existing {
            sqlx::query(
                "UPDATE public.asset_user_accesses
                 SET view_score = $2, last_access = $3, updated_at = $3,
                     action_level = CASE WHEN action_level = 'participate' THEN action_level ELSE 'view' END
                 WHERE id = $1",
            )
            .bind(id)
            .bind(view_score.unwrap_or(0.0) + 1.0)
            .bind(now)
            .execute(pool)
            .await?;
            crate::asset_access::record(id, false);
        } else {
            sqlx::query_scalar::<_, i64>(
                "INSERT INTO public.asset_user_accesses
                    (asset_code, asset_group_code, user_id, context_id, context_type, last_access, created_at, updated_at,
                     asset_category, view_score, action_level, display_name, membership_type, root_account_id)
                 VALUES ($1, 'files', $2, $2, 'User', $3, $3, $3, 'files', 1.0, 'view', $4, 'User', $5) RETURNING id",
            )
            .bind(&code)
            .bind(user_id)
            .bind(now)
            .bind(display_name)
            .bind(root_account_id)
            .fetch_one(pool)
            .await
            .map(|id| crate::asset_access::record(id, false))?;
        }
        Ok(())
    })
    .await
}
