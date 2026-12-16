//! Messages::Partitioner and CanvasPartman::PartitionManager::ByDate.
use chrono::{NaiveDate, TimeDelta};
use sqlx::PgConnection;

use crate::worker::{Env, JobError};

pub(super) async fn process(env: &Env<'_>, prune: bool) -> Result<(), JobError> {
    let timeout = canvas_db::settings::get(env.pool, "partman_timeout_seconds")
        .await?
        .unwrap_or_else(|| "30".into())
        .trim()
        .parse::<u32>()
        .unwrap_or(0);
    let mut tx = env.pool.begin().await?;
    maintain(&mut tx, env.now().date(), prune, timeout).await?;
    tx.commit().await?;
    Ok(())
}

async fn maintain(
    conn: &mut PgConnection,
    today: NaiveDate,
    prune: bool,
    timeout: u32,
) -> Result<(), JobError> {
    // Use the same lock ID as ActiveRecord::Migrator. A transaction lock also
    // releases on cancellation, before the connection returns to the pool.
    let acquired: bool = sqlx::query_scalar(
        "SELECT pg_try_advisory_xact_lock(value::bigint) FROM ar_internal_metadata \
         WHERE key='migrator_advisory_lock_id'",
    )
    .fetch_one(&mut *conn)
    .await?;
    if !acquired {
        return Ok(());
    }
    sqlx::query("SELECT set_config('statement_timeout',$1,true)")
        .bind(format!("{timeout}s"))
        .execute(&mut *conn)
        .await?;
    let guarded: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM ar_internal_metadata WHERE key='guard_dangerous_changes_installed' AND value IS NOT NULL)"
    ).fetch_one(&mut *conn).await?;
    let monday = today.week(chrono::Weekday::Mon).first_day();
    for advance in 0..=2 {
        let start = monday + TimeDelta::weeks(advance);
        let end = start + TimeDelta::weeks(1);
        let name = start.format("messages_%G_%V").to_string();
        let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_tables WHERE schemaname=current_schema() AND tablename=$1)")
            .bind(&name)
            .fetch_one(&mut *conn)
            .await?;
        if exists {
            continue;
        }
        sqlx::query(&format!(
            "CREATE TABLE {name} (LIKE messages INCLUDING ALL, \
             CHECK (created_at >= TIMESTAMP '{start}' AND created_at < TIMESTAMP '{end}')) INHERITS (messages)"
        )).execute(&mut *conn).await?;
        if guarded {
            for event in ["update", "delete"] {
                sqlx::query(&format!(
                    "CREATE TRIGGER guard_excessive_{event}s AFTER {event} ON {name} \
                     REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE FUNCTION guard_excessive_updates()"
                )).execute(&mut *conn).await?;
            }
        }
    }
    if prune {
        let names: Vec<String> = sqlx::query_scalar(
            "SELECT c.relname::text FROM pg_inherits i JOIN pg_class c ON c.oid=i.inhrelid \
             JOIN pg_namespace n ON n.oid=c.relnamespace WHERE i.inhparent='messages'::regclass \
             AND n.nspname=current_schema() AND c.relname ~ '^messages_[0-9]{4}_[0-9]{2}$' ORDER BY 1"
        ).fetch_all(&mut *conn).await?;
        for name in names {
            // CanvasPartman counts from the Monday containing January 1
            // when pruning, even in years where ISO week 1 starts later.
            let year = name[9..13].parse().unwrap();
            let week: i64 = name[14..].parse().unwrap();
            let jan = NaiveDate::from_ymd_opt(year, 1, 1).unwrap();
            let start = jan.week(chrono::Weekday::Mon).first_day() + TimeDelta::weeks(week - 1);
            if start < monday - TimeDelta::weeks(52) {
                sqlx::query(&format!("DROP TABLE {name}"))
                    .execute(&mut *conn)
                    .await?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn precreates_three_weeks_and_prunes_only_expired_partitions() {
        let url = std::env::var("CANVAS_RUST_TEST_DATABASE_URL").unwrap();
        let pool = sqlx::PgPool::connect(&url).await.unwrap();
        let mut tx = pool.begin().await.unwrap();
        // A transaction-private schema keeps the test away from real message history.
        let schema: String = sqlx::query_scalar("SELECT 'msg_test_' || txid_current()::text")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        sqlx::raw_sql(&format!("CREATE SCHEMA {schema}; SET LOCAL search_path={schema}, public;
            CREATE TABLE messages (LIKE public.messages INCLUDING ALL);
            CREATE TABLE ar_internal_metadata(key text, value text);
            INSERT INTO ar_internal_metadata VALUES ('migrator_advisory_lock_id', txid_current()::text),
             ('guard_dangerous_changes_installed','true');
            CREATE TABLE messages_2025_52 () INHERITS (messages);
            CREATE TABLE messages_2026_02 () INHERITS (messages);
            CREATE TABLE messages_2024_01 (id bigint);"))
            .execute(&mut *tx).await.unwrap();
        let today = NaiveDate::from_ymd_opt(2027, 1, 5).unwrap();
        maintain(&mut tx, today, false, 30).await.unwrap();
        let old: bool = sqlx::query_scalar("SELECT to_regclass('messages_2025_52') IS NOT NULL")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        assert!(old);
        maintain(&mut tx, today, true, 30).await.unwrap();
        let tables: Vec<String> = sqlx::query_scalar(
            "SELECT tablename::text FROM pg_tables WHERE schemaname=current_schema() AND tablename LIKE 'messages_%' ORDER BY 1")
            .fetch_all(&mut *tx).await.unwrap();
        assert_eq!(
            tables,
            [
                "messages_2024_01",
                "messages_2026_02",
                "messages_2027_01",
                "messages_2027_02",
                "messages_2027_03"
            ]
        );
        let triggers: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_trigger WHERE tgrelid='messages_2027_01'::regclass AND NOT tgisinternal")
            .fetch_one(&mut *tx).await.unwrap();
        assert_eq!(triggers, 2);
        tx.rollback().await.unwrap();
    }
}
