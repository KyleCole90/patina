//! Rows for wave 7 GraphQL operations (`routes/graphql/ops_wave7.rs`).

use chrono::NaiveDateTime;
use sqlx::PgPool;

/// Saves the participant columns `UpdateDiscussionTopicParticipant` sets.
pub async fn update_topic_participant_prefs(
    pool: &PgPool,
    id: i64,
    expanded: Option<bool>,
    preferred_language: Option<&str>,
    sort_order: &str,
    summary_enabled: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE public.discussion_topic_participants \
         SET expanded = $1, preferred_language = $2, sort_order = $3, \
             summary_enabled = $4, updated_at = $5 WHERE id = $6",
    )
    .bind(expanded)
    .bind(preferred_language)
    .bind(sort_order)
    .bind(summary_enabled)
    .bind(now)
    .bind(id)
    .execute(pool)
    .await
    .map(drop)
}
