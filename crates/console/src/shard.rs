//! Keep the selection local to a single command. Never let a missing table
//! in a selected schema resolve to a same-numbered row on the login shard.
use super::Result;
use canvas_core::id::GlobalId;
use canvas_db as db;
use sqlx::{PgPool, postgres::PgPoolOptions};

pub async fn select_shard<'a>(pool: &PgPool, line: &'a str) -> Result<(PgPool, &'a str)> {
    let mut words = line.split_whitespace();
    if words.next() != Some("on") {
        return Ok((pool.clone(), line));
    }
    let shard: i64 = words.next().ok_or("missing shard")?.parse()?;
    let line = line
        .trim_start()
        .split_once(char::is_whitespace)
        .unwrap()
        .1
        .trim_start()
        .split_once(char::is_whitespace)
        .ok_or("missing command")?
        .1
        .trim_start();
    let cmd: Vec<_> = line.split_whitespace().collect();
    let positions: &[usize] = match cmd.as_slice() {
        ["user" | "account" | "course", "sis" | "login", ..] => &[2],
        [
            "user" | "account" | "course" | "login" | "unlock" | "keys" | "tokens" | "enrollments" | "reports",
            ..,
        ] => &[1],
        ["jobs", "hold" | "unhold" | "requeue", ..]
        | ["key", "create", ..]
        | ["password", "reset", ..]
        | ["grant", "site-admin", ..] => &[2],
        ["flag", ..] => &[3],
        ["token", "masquerade", "default", ..] => &[3, 4],
        ["token", "masquerade", ..] => &[2, 3, 4],
        ["token", "create", "default", ..] => &[3],
        ["token", "create", ..] | ["report", ..] => &[2, 3],
        ["enrollment", ..] => &[1, 2],
        ["jobs", ..] => &[],
        _ => return Err("expected a shard-local command".into()),
    };
    for &index in positions {
        let local = cmd.get(index).ok_or("missing local ID")?;
        GlobalId::parse(&format!("{shard}~{local}")).ok_or("invalid shard or local ID")?;
    }
    if db::default_shard_id(pool).await? == shard {
        return Ok((pool.clone(), line));
    }
    let mut scope = db::shards::read_on(pool, Some(shard)).await?;
    let schema: String = sqlx::query_scalar("SELECT current_schema()::text")
        .fetch_one(&mut *scope)
        .await?;
    scope.commit().await?;
    let server: Option<String> = sqlx::query_scalar(
        r#"SELECT CASE WHEN s.database_server_id IS DISTINCT FROM d.database_server_id
        AND s.database_server_id<>$2 THEN s.database_server_id END FROM public.switchman_shards s
        LEFT JOIN public.switchman_shards d ON d."default" WHERE s.id=$1 AND NOT s."default""#,
    )
    .bind(shard)
    .bind(
        std::env::var("CANVAS_DATABASE_SERVER_ID")
            .or_else(|_| std::env::var("RAILS_ENV"))
            .unwrap_or_else(|_| "test".into()),
    )
    .fetch_one(pool)
    .await?;
    let options = if let Some(server) = server {
        std::env::var(format!("CANVAS_DATABASE_URL_{server}"))?.parse()?
    } else {
        if schema == "public" {
            return Err("invalid shard schema".into());
        }
        (*pool.connect_options()).clone()
    };
    // Several older model callbacks still explicitly qualify public tables.
    if schema != "public"
        && !matches!(
            cmd.as_slice(),
            [
                "user" | "course" | "account" | "login" | "tokens" | "enrollments" | "reports" | "keys" | "unlock",
                ..
            ] | ["flag", "get", ..]
                | ["password", "reset", ..]
                | ["key", "create", ..]
                | ["report", "enqueue", ..]
                | ["jobs", "list" | "failed" | "hold" | "unhold" | "requeue", ..]
        )
    {
        return Err("this operation requires a shard with its own public schema".into());
    }
    let selected = PgPoolOptions::new()
        .max_connections(6)
        .after_connect(move |conn, _| {
            let schema = schema.clone();
            Box::pin(async move {
                sqlx::query_scalar::<_, String>(
                    "SELECT set_config('search_path',quote_ident(nspname)||', pg_temp',false)
                 FROM pg_namespace WHERE nspname::text=$1",
                )
                .bind(schema)
                .fetch_one(&mut *conn)
                .await?;
                sqlx::query("SELECT set_config('canvas.console_shard',$1,false)")
                    .bind(shard.to_string())
                    .execute(conn)
                    .await?;
                Ok(())
            })
        })
        .connect_with(options)
        .await?;
    Ok((selected, line))
}
