//! Ensure this month and two future quiz event partitions on each shard.
use crate::Result;
use sqlx::{Executor, PgPool};

const DDL: &str = include_str!("../../migrate/sql/partitions.sql");

pub async fn create(pool: &PgPool) -> Result<()> {
    let mut schemas: Vec<String> = sqlx::query_scalar(
        r#"SELECT CASE WHEN "default" THEN 'public' ELSE name END FROM public.switchman_shards ORDER BY id"#)
        .fetch_all(pool).await?;
    if schemas.is_empty() {
        schemas.push("public".to_owned())
    }
    let template = DDL
        .split_once("-- partition quiz_submission_events;")
        .ok_or("missing quiz event partition template")?
        .1
        .split("-- partition ")
        .next()
        .unwrap();
    for schema in schemas {
        if !schema
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            return Err("invalid shard name".into());
        }
        let mut tx = pool.begin().await?;
        println!("{}\n{}", "*".repeat(80), "-".repeat(80));
        let locked: bool = sqlx::query_scalar(&format!(
            "SELECT pg_try_advisory_xact_lock(value::bigint) FROM {schema}.ar_internal_metadata WHERE key='migrator_advisory_lock_id'"))
            .fetch_one(&mut *tx).await?;
        if !locked {
            continue;
        }
        let periods: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT to_char(d,'YYYY_FMMM'), d::date::text, (d+interval '1 month')::date::text
             FROM generate_series(date_trunc('month',current_date),date_trunc('month',current_date)+interval '2 months',interval '1 month') AS dates(d)")
            .fetch_all(&mut *tx).await?;
        for (suffix, start, end) in periods {
            let table = format!("quiz_submission_events_{suffix}");
            let exists: bool = sqlx::query_scalar("SELECT to_regclass($1) IS NOT NULL")
                .bind(format!("{schema}.{table}"))
                .fetch_one(&mut *tx)
                .await?;
            if exists {
                continue;
            }
            let mut sql = template
                .replace("\"public\".", &format!("\"{schema}\"."))
                .replace("@suffix", &suffix)
                .replace("@start", &start)
                .replace("@end", &end);
            for column in ["quiz_submission_id", "root_account_id"] {
                let key: String = sqlx::query_scalar(
                    "SELECT 'fk_rails_'||left(encode(sha256(convert_to($1,'UTF8')),'hex'),10)",
                )
                .bind(format!("{table}_{column}_fk"))
                .fetch_one(&mut *tx)
                .await?;
                sql = sql.replacen("@fk", &key, 1);
            }
            tx.execute(sql.as_str()).await?;
        }
        tx.commit().await?;
        println!("Done. Bye!\n{}", "*".repeat(80));
    }
    Ok(())
}
