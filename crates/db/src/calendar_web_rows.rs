//! Queries for calendar web routes (`AppointmentGroupsController#web_index`/
//! `#web_show`, `CalendarEventsController` web writes).

use chrono::NaiveDateTime;
use sqlx::PgPool;

/// Extra `calendar_events` columns rendered by `CalendarEvent#as_json`.
pub async fn calendar_event_extra_cols(
    pool: &PgPool,
    id: i64,
) -> Result<(Option<i64>, Option<String>), sqlx::Error> {
    let row: Option<(Option<i64>, Option<String>)> = sqlx::query_as(
        "SELECT cloned_item_id, migration_id FROM calendar_events WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    Ok(row.unwrap_or((None, None)))
}

/// Upserts an `asset_user_accesses` row for `log_asset_access(..., "participate")`.
#[allow(clippy::too_many_arguments)]
// write-safety: deferred until Rust answers (`asset_access::after_answer`)
pub async fn log_asset_access_participate(
    pool: &PgPool,
    user_id: i64,
    context_type: &str,
    context_id: i64,
    root_account_id: i64,
    asset_code: &str,
    asset_category: &str,
    asset_group_code: &str,
    membership_type: Option<&str>,
    display_name: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let pool = pool.clone();
    let context_type = context_type.to_owned();
    let asset_code = asset_code.to_owned();
    let asset_category = asset_category.to_owned();
    let asset_group_code = crate::asset_access::local_asset_code(asset_group_code);
    let membership_type = membership_type.map(str::to_owned);
    let display_name = crate::asset_access::default_shard_display_name(context_id, display_name).map(str::to_owned);
    crate::asset_access::after_answer(async move {
        let pool = &pool;
        let context_type = context_type.as_str();
        let asset_code = crate::asset_access::local_asset_code(&asset_code);
        let asset_code = asset_code.as_str();
        let asset_category = asset_category.as_str();
        let asset_group_code = asset_group_code.as_str();
        let membership_type = membership_type.as_deref();
        let display_name = display_name.as_deref();
        let existing: Option<(i64, Option<f64>, Option<f64>)> = sqlx::query_as(
            "SELECT id, view_score, participate_score FROM asset_user_accesses
             WHERE user_id = $1 AND context_id = $2 AND context_type = $3 AND asset_code = $4
             ORDER BY id ASC LIMIT 1",
        )
        .bind(user_id)
        .bind(context_id)
        .bind(context_type)
        .bind(asset_code)
        .fetch_optional(pool)
        .await?;

        if let Some((id, view_score, part_score)) = existing {
            { let mut scope = crate::shards::WriteScope::for_parent(pool, 0).await?; let __r = sqlx::query(
                "UPDATE asset_user_accesses
                 SET view_score = $2, participate_score = $3, action_level = 'participate',
                     last_access = $4, updated_at = $4,
                     membership_type = COALESCE($5, membership_type),
                     display_name = COALESCE($6, display_name)
                 WHERE id = $1",
            )
            .bind(id)
            .bind(view_score.unwrap_or(0.0) + 1.0)
            .bind(part_score.unwrap_or(0.0) + 1.0)
            .bind(now)
            .bind(membership_type)
            .bind(display_name)
            .execute(&mut *scope.tx)
            .await?; scope.tx.commit().await?; __r };
            crate::asset_access::record(id, true);
        } else {
            let id: i64 = { let mut scope = crate::shards::WriteScope::for_parent(pool, 0).await?; let __raw = sqlx::query_scalar(
                "INSERT INTO asset_user_accesses (
                    asset_code, asset_group_code, user_id, context_id, context_type,
                    last_access, created_at, updated_at, asset_category, view_score,
                    participate_score, action_level, membership_type, display_name, root_account_id
                 ) VALUES (
                    $1, $2, $3, $4, $5,
                    $6, $6, $6, $7, 1.0,
                    1.0, 'participate', $8, $9, $10
                 ) RETURNING id",
            )
            .bind(asset_code)
            .bind(asset_group_code)
            .bind(scope.stored(user_id)?)
            .bind(scope.stored(context_id)?)
            .bind(context_type)
            .bind(now)
            .bind(asset_category)
            .bind(membership_type)
            .bind(display_name)
            .bind(scope.stored(root_account_id)?)
            .fetch_one(&mut *scope.tx)
            .await?; let __r = scope.returned(__raw)?; scope.tx.commit().await?; __r };
            crate::asset_access::record(id, true);
        }
        Ok(())
    })
    .await
}

/// Upsert an `asset_user_accesses` row for `log_asset_access(..., "view")`.
#[allow(clippy::too_many_arguments)]
// write-safety: deferred until Rust answers (`asset_access::after_answer`)
pub async fn log_asset_access_view(
    pool: &PgPool,
    user_id: i64,
    context_type: &str,
    context_id: i64,
    root_account_id: i64,
    asset_code: &str,
    asset_category: &str,
    asset_group_code: &str,
    membership_type: Option<&str>,
    display_name: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let pool = pool.clone();
    let context_type = context_type.to_owned();
    let asset_code = asset_code.to_owned();
    let asset_category = asset_category.to_owned();
    let asset_group_code = crate::asset_access::local_asset_code(asset_group_code);
    let membership_type = membership_type.map(str::to_owned);
    let display_name = crate::asset_access::default_shard_display_name(context_id, display_name).map(str::to_owned);
    crate::asset_access::after_answer(async move {
        let pool = &pool;
        let context_type = context_type.as_str();
        let asset_code = crate::asset_access::local_asset_code(&asset_code);
        let asset_code = asset_code.as_str();
        let asset_category = asset_category.as_str();
        let asset_group_code = asset_group_code.as_str();
        let membership_type = membership_type.as_deref();
        let display_name = display_name.as_deref();
        let existing: Option<i64> = sqlx::query_scalar(
            "SELECT id FROM asset_user_accesses
             WHERE user_id = $1 AND asset_code = $2 AND context_id = $3 AND context_type = $4
             LIMIT 1",
        )
        .bind(user_id)
        .bind(asset_code)
        .bind(context_id)
        .bind(context_type)
        .fetch_optional(pool)
        .await?;

        if let Some(id) = existing {
            { let mut scope = crate::shards::WriteScope::for_parent(pool, 0).await?; let __r = sqlx::query(
                "UPDATE asset_user_accesses
                 SET last_access = $2,
                     updated_at = $2,
                     view_score = COALESCE(view_score, 0) + 1.0,
                     membership_type = COALESCE(membership_type, $3),
                     display_name = $4
                 WHERE id = $1",
            )
            .bind(id)
            .bind(now)
            .bind(membership_type)
            .bind(display_name)
            .execute(&mut *scope.tx)
            .await?; scope.tx.commit().await?; __r };
        } else {
            { let mut scope = crate::shards::WriteScope::for_parent(pool, 0).await?; let __r = sqlx::query(
                "INSERT INTO asset_user_accesses (
                    asset_code, asset_group_code, user_id, context_id, context_type,
                    last_access, created_at, updated_at, asset_category, view_score,
                    participate_score, action_level, membership_type, display_name, root_account_id
                 ) VALUES (
                    $1, $2, $3, $4, $5,
                    $6, $6, $6, $7, 1.0,
                    NULL, 'view', $8, $9, $10
                 )",
            )
            .bind(asset_code)
            .bind(asset_group_code)
            .bind(scope.stored(user_id)?)
            .bind(scope.stored(context_id)?)
            .bind(context_type)
            .bind(now)
            .bind(asset_category)
            .bind(membership_type)
            .bind(display_name)
            .bind(scope.stored(root_account_id)?)
            .execute(&mut *scope.tx)
            .await?; scope.tx.commit().await?; __r };
        }
        Ok(())
    })
    .await
}

/// First active/invited enrollment type or group membership type for `log_asset_access`.
pub async fn context_membership_type(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    user_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    match context_type {
        "Course" => {
            sqlx::query_scalar(
                "SELECT type FROM enrollments
                 WHERE course_id = $1 AND user_id = $2
                   AND workflow_state NOT IN ('deleted', 'rejected', 'inactive')
                 ORDER BY id ASC LIMIT 1",
            )
            .bind(context_id)
            .bind(user_id)
            .fetch_optional(pool)
            .await
        }
        "Group" => {
            let exists: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM group_memberships
                 WHERE group_id = $1 AND user_id = $2 AND workflow_state = 'accepted')",
            )
            .bind(context_id)
            .bind(user_id)
            .fetch_one(pool)
            .await?;
            Ok(exists.then(|| "GroupMembership".to_string()))
        }
        "Account" => {
            let exists: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM account_users
                 WHERE account_id = $1 AND user_id = $2 AND workflow_state = 'active')",
            )
            .bind(context_id)
            .bind(user_id)
            .fetch_one(pool)
            .await?;
            Ok(exists.then(|| "AccountUser".to_string()))
        }
        "User" if context_id == user_id => Ok(Some("User".to_owned())),
        _ => Ok(None),
    }
}

/// Whether `user_id` is in `@group.appointments_participants.pluck(:user_id)`
/// or `@group.users_with_reservations_through_group`.
pub async fn has_reservation(pool: &PgPool, ag_id: i64, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM calendar_events ce
           JOIN calendar_events a ON a.id = ce.parent_calendar_event_id
           WHERE a.context_type = 'AppointmentGroup' AND a.context_id = $1
             AND a.workflow_state <> 'deleted' AND ce.workflow_state <> 'deleted'
             AND (ce.user_id = $2 OR (ce.context_type = 'Group' AND EXISTS (
               SELECT 1 FROM group_memberships gm
               WHERE gm.group_id = ce.context_id AND gm.workflow_state <> 'deleted' AND gm.user_id = $2))))",
    )
    .bind(ag_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}
