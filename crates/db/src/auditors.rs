//! The `Auditors::ActiveRecord` tables (app/models/auditors/). Each is
//! partitioned by month on `created_at` (canvas_partman), so a record goes
//! into its month's child table, `<table>_<year>_<month>`.

use chrono::{Datelike, NaiveDateTime};
use sqlx::PgConnection;

/// `Auditors::FeatureFlag::Record`, with shard-local ids.
pub struct FeatureFlagRecord<'a> {
    pub uuid: &'a str,
    pub feature_flag_id: i64,
    pub root_account_id: i64,
    pub context_type: &'a str,
    pub context_id: i64,
    pub feature_name: &'a str,
    pub state_before: &'a str,
    pub state_after: &'a str,
    pub request_id: &'a str,
    pub user_id: Option<i64>,
    /// `Time.zone.at(created_at.to_i)`: whole seconds.
    pub created_at: NaiveDateTime,
}

/// `infer_partition_table_name` for `:months`: the month isn't zero-padded.
pub fn partition(table: &str, at: NaiveDateTime) -> String {
    format!("{table}_{}_{}", at.year(), at.month())
}

/// Whether the month's child table exists. Rails creates a missing one;
/// the port leaves that to Rails.
pub async fn partition_exists(conn: &mut PgConnection, table: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT to_regclass('public.' || $1) IS NOT NULL")
        .bind(table)
        .fetch_one(conn)
        .await
}

pub const FEATURE_FLAG_TABLE: &str = "auditor_feature_flag_records";

/// `Auditors::FeatureFlag::Stream.insert(record)`.
pub async fn insert_feature_flag(conn: &mut PgConnection, r: &FeatureFlagRecord<'_>) -> Result<(), sqlx::Error> {
    let table = partition(FEATURE_FLAG_TABLE, r.created_at);
    sqlx::query(&format!(
        "INSERT INTO public.{table} (uuid, feature_flag_id, root_account_id, context_type, context_id, feature_name,
           event_type, state_before, state_after, request_id, user_id, created_at)
         VALUES ($1, $2, $3, $4, $5, $6, 'feature_flag', $7, $8, $9, $10, $11)"
    ))
    .bind(r.uuid)
    .bind(r.feature_flag_id)
    .bind(r.root_account_id)
    .bind(r.context_type)
    .bind(r.context_id)
    .bind(r.feature_name)
    .bind(r.state_before)
    .bind(r.state_after)
    .bind(r.request_id)
    .bind(r.user_id)
    .bind(r.created_at)
    .execute(conn)
    .await
    .map(drop)
}
