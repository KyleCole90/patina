//! `blackout_dates` rows for `BlackoutDatesController` (index, show, create,
//! update, destroy) in a Course or Account context. `bulk_update` lives in
//! `pacing_rows`.

use chrono::NaiveDateTime;
use crate::civil_date::CivilDate;
use sqlx::{Error, PgPool};

pub use crate::pacing_rows::BlackoutDateRow;

const COLS: &str = "id, context_type, context_id, start_date, end_date, event_title, \
                    created_at, updated_at, root_account_id";

/// `@context.blackout_dates.order(:start_date)`: ties stay in heap order, as Rails'.
pub async fn for_context(pool: &PgPool, context_type: &str, context_id: i64) -> Result<Vec<BlackoutDateRow>, Error> {
    sqlx::query_as(&format!(
        "SELECT {COLS} FROM public.blackout_dates \
         WHERE context_id = $1 AND context_type = $2 ORDER BY start_date ASC"
    ))
    .bind(context_id)
    .bind(context_type)
    .fetch_all(pool)
    .await
}

/// `@context.blackout_dates.find(id)`.
pub async fn find(pool: &PgPool, context_type: &str, context_id: i64, id: i64) -> Result<Option<BlackoutDateRow>, Error> {
    sqlx::query_as(&format!(
        "SELECT {COLS} FROM public.blackout_dates \
         WHERE context_id = $1 AND context_type = $2 AND id = $3 LIMIT 1"
    ))
    .bind(context_id)
    .bind(context_type)
    .bind(id)
    .fetch_optional(pool)
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn insert(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    start_date: CivilDate,
    end_date: CivilDate,
    event_title: &str,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<BlackoutDateRow, Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, context_id).await?;
    let mut __res: BlackoutDateRow = {
    sqlx::query_as(&format!(
        "INSERT INTO blackout_dates \
           (context_type, context_id, start_date, end_date, event_title, created_at, updated_at, root_account_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $6, $7) RETURNING {COLS}"
    ))
    .bind(context_type)
    .bind(scope.stored(context_id)?)
    .bind(start_date)
    .bind(end_date)
    .bind(event_title)
    .bind(now)
    .bind(scope.stored(root_account_id)?)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.context_id = scope.returned(__res.context_id)?;
    __res.root_account_id = scope.returned(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn update(
    pool: &PgPool,
    id: i64,
    start_date: CivilDate,
    end_date: CivilDate,
    event_title: &str,
    now: NaiveDateTime,
) -> Result<BlackoutDateRow, Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let mut __res: BlackoutDateRow = {
    sqlx::query_as(&format!(
        "UPDATE blackout_dates SET start_date = $2, end_date = $3, event_title = $4, updated_at = $5 \
         WHERE id = $1 RETURNING {COLS}"
    ))
    .bind(scope.stored(id)?)
    .bind(start_date)
    .bind(end_date)
    .bind(event_title)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.context_id = scope.returned(__res.context_id)?;
    __res.root_account_id = scope.returned(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn delete(pool: &PgPool, id: i64) -> Result<(), Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query("DELETE FROM blackout_dates WHERE id = $1")
        .bind(scope.stored(id)?)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}
