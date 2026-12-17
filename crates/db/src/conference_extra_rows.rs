//! DB queries for extended `ConferencesController` actions (`update`,
//! `destroy`, `close`, `recording_ready`, `settings`, `recording`,
//! `delete_recording`).

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgConnection, PgPool};

#[derive(Debug, Clone, FromRow)]
pub struct ConferenceFullRow {
    pub id: i64,
    pub title: Option<String>,
    pub conference_type: Option<String>,
    pub conference_key: Option<String>,
    pub context_id: i64,
    pub context_type: String,
    pub user_id: Option<i64>,
    pub started_at: Option<NaiveDateTime>,
    pub ended_at: Option<NaiveDateTime>,
    pub start_at: Option<crate::civil_date::WideTime>,
    pub end_at: Option<crate::civil_date::WideTime>,
    pub description: Option<String>,
    pub duration: Option<f64>,
    pub settings: Option<String>,
    pub uuid: Option<String>,
    pub context_code: Option<String>,
    #[sqlx(rename = "type")]
    pub kind: Option<String>,
    pub recording_ready: Option<bool>,
    pub root_account_id: i64,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub has_calendar_event: bool,
}

pub async fn find_conference_full(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    id: i64,
) -> Result<Option<ConferenceFullRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT wc.id, wc.title, wc.conference_type, wc.conference_key, wc.context_id, wc.context_type, \
         wc.user_id, wc.started_at, wc.ended_at, wc.start_at, wc.end_at, wc.description, wc.duration, \
         wc.settings, wc.uuid, wc.context_code, wc.type, wc.recording_ready, wc.root_account_id, \
         wc.created_at, wc.updated_at, \
         EXISTS(SELECT 1 FROM calendar_events ce WHERE ce.web_conference_id = wc.id AND ce.workflow_state <> 'deleted') AS has_calendar_event \
         FROM web_conferences wc \
         WHERE wc.context_type = $1 AND wc.context_id = $2 AND wc.id = $3",
    )
    .bind(context_type)
    .bind(context_id)
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn mark_recording_ready(
    pool: &PgPool,
    id: i64,
    context_type: &str,
    context_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("UPDATE web_conferences SET recording_ready = true, updated_at = $2 WHERE id = $1")
        .bind(id)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    touch_ctx(&mut tx, context_type, context_id, now).await?;
    tx.commit().await
}

pub async fn close_conference_ctx(
    pool: &PgPool,
    id: i64,
    context_type: &str,
    context_id: i64,
    settings: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    if let Some(s) = settings {
        sqlx::query(
            "UPDATE web_conferences SET ended_at = $2, start_at = COALESCE(start_at, started_at), \
             end_at = COALESCE(end_at, $2), settings = $3, updated_at = $2 WHERE id = $1",
        )
        .bind(id)
        .bind(now)
        .bind(s)
        .execute(&mut *tx)
        .await?;
    } else {
        sqlx::query(
            "UPDATE web_conferences SET ended_at = $2, start_at = COALESCE(start_at, started_at), \
             end_at = COALESCE(end_at, $2), updated_at = $2 WHERE id = $1",
        )
        .bind(id)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    }
    touch_ctx(&mut tx, context_type, context_id, now).await?;
    tx.commit().await
}

pub async fn destroy_conference(pool: &PgPool, id: i64) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM web_conference_participants WHERE web_conference_id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE calendar_events SET web_conference_id = NULL WHERE web_conference_id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM web_conferences WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

#[allow(clippy::too_many_arguments)]
pub async fn update_conference_row(
    tx: &mut PgConnection,
    id: i64,
    title: &str,
    description: Option<&str>,
    duration: Option<f64>,
    start_at: Option<crate::civil_date::WideTime>,
    end_at: Option<crate::civil_date::WideTime>,
    settings: &str,
    user_id: Option<i64>,
    context_type: &str,
    context_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE web_conferences SET title = $2, description = $3, duration = $4, \
         start_at = $5, end_at = $6, settings = $7, user_id = $8, updated_at = $9 WHERE id = $1",
    )
    .bind(id)
    .bind(title)
    .bind(description)
    .bind(duration)
    .bind(start_at)
    .bind(end_at)
    .bind(settings)
    .bind(user_id)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    touch_ctx(tx, context_type, context_id, now).await
}

pub async fn touch_ctx(
    tx: &mut PgConnection,
    context_type: &str,
    context_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    match context_type {
        "Course" => {
            sqlx::query("UPDATE courses SET updated_at = $2 WHERE id = $1")
                .bind(context_id)
                .bind(now)
                .execute(&mut *tx)
                .await?;
        }
        "Group" => {
            sqlx::query("UPDATE groups SET updated_at = $2 WHERE id = $1")
                .bind(context_id)
                .bind(now)
                .execute(&mut *tx)
                .await?;
        }
        _ => {}
    }
    Ok(())
}
