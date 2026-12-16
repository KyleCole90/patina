//! Extension objects belong to the database and can predate the shard.
use crate::Result;
use sqlx::{PgConnection, query_scalar};

async fn namespace(db: &mut PgConnection, extension: &str) -> Result<Option<String>> {
    Ok(query_scalar("SELECT quote_ident(n.nspname) FROM pg_extension e JOIN pg_namespace n ON n.oid=e.extnamespace WHERE e.extname=$1")
        .bind(extension).fetch_optional(db).await?)
}

pub async fn resolve(
    db: &mut PgConnection,
    mut sql: String,
    schema: &str,
    production: bool,
) -> Result<String> {
    if production && sql.contains("canvas_readonly_user") {
        sql = sql
            .split_inclusive('\n')
            .filter(|line| !line.contains("canvas_readonly_user"))
            .collect();
    }
    if sql.contains("public.vector") {
        if let Some(ns) = namespace(db, "vector").await? {
            sql = sql.replace("public.vector", &format!("{ns}.vector"));
        }
    }
    if !sql.contains("public.gin_trgm_ops") {
        return Ok(sql);
    }
    if let Some(rest) = sql.strip_prefix("CREATE EXTENSION IF NOT EXISTS pg_trgm SCHEMA public;") {
        // Rails attempts this in a savepoint. An unavailable extension or a
        // role without CREATE should not abort the rest of InitCanvasDb.
        sqlx::query("SAVEPOINT trgm").execute(&mut *db).await?;
        if sqlx::query(&format!(
            "CREATE EXTENSION IF NOT EXISTS pg_trgm SCHEMA \"{schema}\""
        ))
        .execute(&mut *db)
        .await
        .is_err()
        {
            sqlx::query("ROLLBACK TO trgm").execute(&mut *db).await?;
        }
        sqlx::query("RELEASE trgm").execute(&mut *db).await?;
        sql = rest.to_owned();
    }
    if let Some(ns) = namespace(db, "pg_trgm").await? {
        return Ok(sql.replace("public.gin_trgm_ops", &format!("{ns}.gin_trgm_ops")));
    }
    // Only remove complete index statements. Never split function bodies on ';'.
    while let Some(end) = sql.find("public.gin_trgm_ops") {
        let start = sql[..end]
            .rfind("CREATE INDEX ")
            .ok_or("Missing trigram index")?;
        let length = sql[end..].find(';').ok_or("Unterminated trigram index")?;
        sql.replace_range(start..=end + length, "");
    }
    Ok(sql)
}
