//! Writes of `ConferencesController#join`: the attendee row and the
//! conference's saves (`add_attendee`, `restart`, `initiate_conference`).

use chrono::NaiveDateTime;
use sqlx::{PgConnection, PgPool};

/// The participant row's `participation_type`, if the user has a row.
pub async fn participant_type(pool: &PgPool, conference_id: i64, user_id: i64) -> Result<Option<Option<String>>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT participation_type FROM public.web_conference_participants \
         WHERE web_conference_id = $1 AND user_id = $2 ORDER BY id LIMIT 1",
    )
    .bind(conference_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// The columns a join's saves change.
#[derive(Clone, Debug, PartialEq)]
pub struct ConferenceTimes {
    pub started_at: Option<NaiveDateTime>,
    pub start_at: Option<crate::civil_date::WideTime>,
    pub end_at: Option<crate::civil_date::WideTime>,
    pub ended_at: Option<NaiveDateTime>,
    pub conference_key: Option<String>,
    pub settings: Option<String>,
}

/// A conference `save` that changed columns.
pub async fn update_conference(
    conn: &mut PgConnection,
    conference_id: i64,
    c: &ConferenceTimes,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE web_conferences SET started_at = $2, start_at = $3, end_at = $4, ended_at = $5, \
         conference_key = $6, settings = $7, updated_at = $8 WHERE id = $1",
    )
    .bind(conference_id)
    .bind(c.started_at)
    .bind(c.start_at)
    .bind(c.end_at)
    .bind(c.ended_at)
    .bind(c.conference_key.as_deref())
    .bind(c.settings.as_deref())
    .bind(now)
    .execute(conn)
    .await
    .map(drop)
}

/// `touch`: only `updated_at`.
pub async fn touch_conference(pool: &PgPool, conference_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, conference_id).await?;
    let __res = {
    sqlx::query("UPDATE web_conferences SET updated_at = $2 WHERE id = $1")
        .bind(scope.stored(conference_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// The conference's `uuid` (`feed_code` uses it).
pub async fn conference_uuid(pool: &PgPool, conference_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT uuid FROM public.web_conferences WHERE id = $1")
        .bind(conference_id)
        .fetch_optional(pool)
        .await
        .map(Option::flatten)
}

/// The conference author's `name` column (`user["name"]`).
pub async fn user_name(pool: &PgPool, user_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT name FROM public.users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(pool)
        .await
        .map(Option::flatten)
}
