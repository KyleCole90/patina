//! Run Canvas forward migrations on explicitly selected PostgreSQL schemas.
use sqlx::{Connection, Executor, PgConnection, query, query_scalar};
use std::{collections::HashSet, env, time::Instant};

use canvas_migrate::brand;

mod data;
mod extensions;

mod partitions;
mod setup;
use canvas_migrate::{Result, installer};

struct Migration {
    version: &'static str,
    tag: &'static str,
    atomic: bool,
    name: &'static str,
    sql: &'static str,
}

fn catalog() -> impl Iterator<Item = Migration> {
    include_str!("../sql/migrations.sql")
        .split("-- migration ")
        .skip(1)
        .map(|chunk| {
            let (header, sql) = chunk.split_once('\n').unwrap();
            let mut words = header.split_whitespace();
            Migration {
                version: words.next().unwrap(),
                tag: words.next().unwrap(),
                atomic: words.next().unwrap() == "atomic",
                name: words.next().unwrap(),
                sql,
            }
        })
}

async fn metadata(db: &mut PgConnection, key: &str, value: &str) -> Result<()> {
    query(
        "INSERT INTO ar_internal_metadata (key,value,created_at,updated_at)
           VALUES ($1,$2,now(),now()) ON CONFLICT (key) DO UPDATE
           SET value=excluded.value,updated_at=now()
           WHERE ar_internal_metadata.value IS DISTINCT FROM excluded.value",
    )
    .bind(key)
    .bind(value)
    .execute(db)
    .await?;
    Ok(())
}

fn qualify(sql: &str, schema: &str) -> String {
    sql.replace("\"public\".", &format!("\"{schema}\"."))
        .replace("SCHEMA \"public\"", &format!("SCHEMA \"{schema}\""))
        .replace("search_path TO public", &format!("search_path TO {schema}"))
}

impl Migration {
    async fn apply(&self, db: &mut PgConnection, schema: &str, environment: &str) -> Result<()> {
        let start = Instant::now();
        println!("{:=<79}", format!("==  {}: migrating ", self.name));
        if self.atomic {
            let mut tx = db.begin().await?;
            self.execute(&mut tx, schema, environment).await?;
            tx.commit().await?;
        } else {
            self.execute(db, schema, environment).await?;
        }
        println!(
            "{:=<79}\n",
            format!(
                "==  {}: migrated ({:.4}s) ",
                self.name,
                start.elapsed().as_secs_f64()
            )
        );
        Ok(())
    }

    async fn execute(&self, db: &mut PgConnection, schema: &str, environment: &str) -> Result<()> {
        data::run(db, self.version, environment, schema).await?;
        // Rails runs concurrent indexes outside a transaction. Preserve statement
        // boundaries without splitting semicolons inside PL/pgSQL functions.
        for statement in self
            .sql
            .split("-- statement\n")
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let sql = extensions::resolve(
                db,
                qualify(statement, schema),
                schema,
                environment == "production",
            )
            .await?;
            if !sql.trim().is_empty() {
                db.execute(sql.as_str()).await?;
            }
        }
        if self.version == "20101210192618" {
            metadata(db, "guard_dangerous_changes_installed", "true").await?;
        }
        query("INSERT INTO schema_migrations(version) VALUES ($1)")
            .bind(self.version)
            .execute(&mut *db)
            .await?;
        Ok(())
    }
}

async fn migrate(url: &str, schema: &str, environment: &str, tag: &str) -> Result<()> {
    // One physical connection per shard. Dropping it on failure releases
    // the session lock and rolls back any unfinished migration.
    let mut db = PgConnection::connect(url).await?;
    if !query_scalar::<_, bool>("SELECT EXISTS (SELECT FROM pg_namespace WHERE nspname=$1)")
        .bind(schema)
        .fetch_one(&mut db)
        .await?
    {
        return Err(format!("Unknown schema {schema}").into());
    }
    db.execute(format!("SET search_path TO \"{schema}\"; SET TIME ZONE 'UTC'").as_str())
        .await?;
    db.execute(include_str!("../sql/bootstrap.sql")).await?;
    let current: Option<String> =
        query_scalar("SELECT value FROM ar_internal_metadata WHERE key='environment'")
            .fetch_optional(&mut db)
            .await?;
    if current.as_deref().is_some_and(|e| e != environment) {
        return Err("database environment mismatch".into());
    }
    let vector: bool =
        query_scalar("SELECT EXISTS (SELECT FROM pg_available_extensions WHERE name='vector')")
            .fetch_one(&mut db)
            .await?;
    let versions: HashSet<String> = query_scalar("SELECT version FROM schema_migrations")
        .fetch_all(&mut db)
        .await?
        .into_iter()
        .collect();
    let setup = tag == "initial_setup";
    let pending: Vec<_> = catalog()
        .filter(|m| {
            (setup || tag == "all" || tag == m.tag)
                && !versions.contains(m.version)
                && match m.version {
                    "20230901164455" | "20230901164555" => vector,
                    "99999999999999999999" => environment == "test",
                    "937157303960263479" | "937157303960263480" => environment != "test",
                    _ => true,
                }
        })
        .collect();
    if pending.is_empty() && !setup {
        return Ok(());
    }
    // Switchman::ActiveRecord::Migrator uses the shard name, not the DB name.
    let lock = 2053462845_i64 * i64::from(crc32fast::hash(schema.as_bytes()));
    if !query_scalar::<_, bool>("SELECT pg_try_advisory_lock($1)")
        .bind(lock)
        .fetch_one(&mut db)
        .await?
    {
        return Err(format!("Migration in progress on {schema}").into());
    }
    metadata(&mut db, "migrator_advisory_lock_id", &lock.to_string()).await?;
    db.execute(include_str!("../sql/collations.sql")).await?;
    metadata(&mut db, "environment", environment).await?;
    for m in pending {
        if !query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT FROM schema_migrations WHERE version=$1)",
        )
        .bind(m.version)
        .fetch_one(&mut db)
        .await?
        {
            m.apply(&mut db, schema, environment)
                .await
                .map_err(|e| format!("{schema}/{} {}: {e}", m.version, m.name))?;
        }
    }
    if environment != "test" {
        canvas_migrate::invalidate("rails80:schema_cache")?;
    }
    if setup {
        setup::install(&mut db, environment).await?;
    }
    db.close().await?;
    Ok(())
}

// The test harness supplies a database per slot. Preparing an existing target
// is non-destructive, unlike db:test:reset.
async fn prepare(url: &str) -> Result<()> {
    let options = url.parse::<sqlx::postgres::PgConnectOptions>()?;
    let name = options
        .get_database()
        .ok_or("Specify a test database in DATABASE_URL")?
        .to_owned();
    if !(name == "canvas_test" || name.starts_with("canvas_test_"))
        || name.len() > 63
        || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Err("prepare expects canvas_test or canvas_test_<slot>".into());
    }
    let mut admin = PgConnection::connect_with(&options.database("postgres")).await?;
    if !query_scalar::<_, bool>("SELECT EXISTS(SELECT FROM pg_database WHERE datname=$1)")
        .bind(&name)
        .fetch_one(&mut admin)
        .await?
    {
        admin
            .execute(format!("CREATE DATABASE \"{name}\"").as_str())
            .await?;
    }
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let mut args = env::args().skip(1);
    let environment = args.next().unwrap_or_default();
    let mut tag = args.next().unwrap_or_else(|| "all".into());
    let mut schemas: Vec<_> = args.collect();
    if schemas.is_empty() {
        schemas.push("public".into());
    }
    let create = environment == "test" && tag == "prepare";
    if create {
        tag = "all".into();
    }
    if !matches!(environment.as_str(), "test" | "development" | "production")
        || !(matches!(tag.as_str(), "all" | "predeploy" | "postdeploy")
            || (matches!(tag.as_str(), "initial_setup" | "generate_security_key")
                && schemas == ["public"]))
        || schemas.iter().any(|s| {
            s.is_empty()
                || s.len() > 63
                || !s
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
                || s.starts_with("pg_")
                || s == "information_schema"
        })
    {
        return Err("usage: canvas-migrate test|development|production [all|predeploy|postdeploy|prepare|initial_setup|generate_security_key [schema ...]]".into());
    }
    if tag == "generate_security_key" {
        installer::security(&environment)?;
        return Ok(());
    }
    let url = env::var("DATABASE_URL")?;
    if create {
        prepare(&url).await?;
    }
    for schema in schemas {
        migrate(&url, &schema, &environment, &tag).await?;
    }
    Ok(())
}
