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
    async fn apply(
        &self,
        db: &mut PgConnection,
        schema: &str,
        environment: &str,
        is_default: bool,
    ) -> Result<()> {
        let start = Instant::now();
        println!("{:=<79}", format!("==  {}: migrating ", self.name));
        if self.atomic {
            let mut tx = db.begin().await?;
            self.execute(&mut tx, schema, environment, is_default).await?;
            tx.commit().await?;
        } else {
            self.execute(db, schema, environment, is_default).await?;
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

    async fn execute(
        &self,
        db: &mut PgConnection,
        schema: &str,
        environment: &str,
        is_default: bool,
    ) -> Result<()> {
        data::run(db, self.version, environment, schema, is_default).await?;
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

struct Target {
    url: String,
    schema: String,
    environment: String,
    metadata_env: String,
    tag: String,
    shard_id: Option<i64>,
    is_default: bool,
    server_id: Option<String>,
    jobs_url: Option<String>,
}

async fn migrate(target: &Target) -> Result<()> {
    let schema = target.schema.as_str();
    let environment = target.environment.as_str();
    let tag = target.tag.as_str();
    // One physical connection per shard. Dropping it on failure releases
    // the session lock and rolls back any unfinished migration.
    let mut db = PgConnection::connect(&target.url).await?;
    if !query_scalar::<_, bool>("SELECT EXISTS (SELECT FROM pg_namespace WHERE nspname=$1)")
        .bind(schema)
        .fetch_one(&mut db)
        .await?
    {
        return Err(format!("Unknown schema {schema}").into());
    }
    db.execute(format!("SET search_path TO \"{schema}\"; SET TIME ZONE 'UTC'").as_str())
        .await?;
    if let Some(sid) = target.shard_id {
        query("SELECT set_config('canvas.migrate_shard_id', $1, false)")
            .bind(sid.to_string())
            .execute(&mut db)
            .await?;
    }
    if let Some(server) = &target.server_id {
        query("SELECT set_config('canvas.migrate_server_id', $1, false)")
            .bind(server)
            .execute(&mut db)
            .await?;
    }
    if let Some(jobs_url) = &target.jobs_url {
        query("SELECT set_config('canvas.migrate_jobs_url', $1, false)")
            .bind(jobs_url)
            .execute(&mut db)
            .await?;
    }
    db.execute(include_str!("../sql/bootstrap.sql")).await?;
    let current: Option<String> =
        query_scalar("SELECT value FROM ar_internal_metadata WHERE key='environment'")
            .fetch_optional(&mut db)
            .await?;
    if current.as_deref().is_some_and(|e| e != target.metadata_env) {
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
    metadata(&mut db, "environment", &target.metadata_env).await?;
    for m in pending {
        if !query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT FROM schema_migrations WHERE version=$1)",
        )
        .bind(m.version)
        .fetch_one(&mut db)
        .await?
        {
            m.apply(&mut db, schema, environment, target.is_default)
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

fn valid_schema(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 63
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
        && !s.starts_with("pg_")
        && s != "information_schema"
}

fn expand_erb_env(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find("<%=") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 3..];
        let Some(end) = after.find("%>") else {
            out.push_str(&rest[start..]);
            return out;
        };
        let expr = after[..end].trim();
        let val = if let Some(inner) = expr
            .strip_prefix("ENV.fetch(")
            .and_then(|s| s.strip_suffix(')'))
        {
            let mut parts = inner.splitn(2, ',');
            let key = parts
                .next()
                .unwrap_or_default()
                .trim()
                .trim_matches(|c| c == '\'' || c == '"');
            let default = parts
                .next()
                .unwrap_or_default()
                .trim()
                .trim_matches(|c| c == '\'' || c == '"');
            env::var(key).unwrap_or_else(|_| default.to_owned())
        } else if let Some(inner) = expr.strip_prefix("ENV[").and_then(|s| s.strip_suffix(']')) {
            let key = inner.trim().trim_matches(|c| c == '\'' || c == '"');
            env::var(key).unwrap_or_default()
        } else {
            String::new()
        };
        out.push_str(&val);
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    out
}

fn server_url_from_database_yml(server_id: &str) -> Result<Option<String>> {
    let root = std::path::PathBuf::from(env::var_os("CANVAS_ROOT").unwrap_or_else(|| ".".into()));
    let path = root.join("config/database.yml");
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return Ok(None);
    };
    let expanded = expand_erb_env(&raw);
    let doc = canvas_core::yaml::decode(&expanded).map_err(|e| format!("database.yml: {e:?}"))?;
    let json = doc.as_json().map_err(|e| format!("database.yml: {e:?}"))?;
    let Some(section) = json.get(server_id).and_then(|v| v.as_object()) else {
        return Ok(None);
    };
    if let Some(url) = section.get("url").and_then(|v| v.as_str()) {
        return Ok(Some(url.to_owned()));
    }
    let host = section
        .get("host")
        .and_then(|v| v.as_str())
        .unwrap_or("localhost");
    let port = section.get("port").and_then(|v| v.as_u64()).unwrap_or(5432);
    let user = section
        .get("username")
        .and_then(|v| v.as_str())
        .unwrap_or("postgres");
    let pass = section
        .get("password")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let db = section
        .get("database")
        .and_then(|v| v.as_str())
        .ok_or_else(|| format!("database.yml section {server_id} missing database"))?;
    let auth = if pass.is_empty() {
        user.to_owned()
    } else {
        format!("{user}:{pass}")
    };
    Ok(Some(format!("postgres://{auth}@{host}:{port}/{db}")))
}

fn resolve_server_url(server_id: &str) -> Result<String> {
    if let Ok(url) = env::var(format!("CANVAS_DATABASE_URL_{server_id}"))
        .or_else(|_| env::var(format!("CANVAS_DATABASE_URL_{}", server_id.to_ascii_uppercase())))
    {
        return Ok(url);
    }
    if let Some(url) = server_url_from_database_yml(server_id)? {
        return Ok(url);
    }
    Err(format!("Missing CANVAS_DATABASE_URL_{server_id} or database.yml entry for {server_id}").into())
}

fn match_server_filter(server: &str, filter: &str) -> bool {
    let (neg, list) = match filter.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, filter),
    };
    let matched = list.split(',').any(|item| item.trim() == server);
    if neg { !matched } else { matched }
}

fn match_shard_filter(id: i64, is_default: bool, filter: &str) -> Result<bool> {
    let mut positives = Vec::new();
    let mut negatives = Vec::new();
    for raw in filter.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let (neg, item) = match raw.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, raw),
        };
        let hit = if item == "default" {
            is_default
        } else if let Some((lo, hi)) = item.split_once("...") {
            let lo: i64 = if lo.is_empty() { i64::MIN } else { lo.parse()? };
            let hi: i64 = if hi.is_empty() { i64::MAX } else { hi.parse()? };
            id >= lo && id < hi
        } else if let Some((lo, hi)) = item.split_once("..") {
            let lo: i64 = if lo.is_empty() { i64::MIN } else { lo.parse()? };
            let hi: i64 = if hi.is_empty() { i64::MAX } else { hi.parse()? };
            id >= lo && id <= hi
        } else {
            id == item.parse::<i64>()?
        };
        if neg {
            negatives.push(hit);
        } else {
            positives.push(hit);
        }
    }
    if negatives.iter().any(|&h| h) {
        return Ok(false);
    }
    Ok(positives.is_empty() || positives.iter().any(|&h| h))
}

async fn discover_targets(
    default_url: &str,
    environment: &str,
    tag: &str,
) -> Result<Vec<Target>> {
    let mut conn = PgConnection::connect(default_url).await?;
    let has_shards: bool = query_scalar(
        "SELECT EXISTS (SELECT FROM information_schema.tables WHERE table_schema='public' AND table_name='switchman_shards')",
    )
    .fetch_one(&mut conn)
    .await?;
    if !has_shards {
        return Ok(vec![Target {
            url: default_url.to_owned(),
            schema: "public".into(),
            environment: environment.to_owned(),
            metadata_env: environment.to_owned(),
            tag: tag.to_owned(),
            shard_id: None,
            is_default: true,
            server_id: None,
            jobs_url: None,
        }]);
    }
    let rows: Vec<(i64, Option<String>, Option<String>, bool)> = sqlx::query_as(
        r#"SELECT id, name, database_server_id, "default" FROM public.switchman_shards
           ORDER BY database_server_id IS NOT NULL, database_server_id, id"#,
    )
    .fetch_all(&mut conn)
    .await?;
    let default_server = env::var("CANVAS_DATABASE_SERVER_ID")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| {
            rows.iter()
                .find(|r| r.3)
                .and_then(|r| r.2.clone())
        })
        .unwrap_or_else(|| environment.to_owned());
    let server_filter = env::var("DATABASE_SERVER").ok().filter(|s| !s.is_empty());
    let shard_filter = env::var("SHARD").ok().filter(|s| !s.is_empty());
    let mut targets = Vec::new();
    for (id, name, db_server_id, is_default) in rows {
        let server = db_server_id.clone().unwrap_or_else(|| default_server.clone());
        if let Some(filter) = &server_filter
            && !match_server_filter(&server, filter)
        {
            continue;
        }
        if let Some(filter) = &shard_filter
            && !match_shard_filter(id, is_default, filter)?
        {
            continue;
        }
        let schema = name
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "public".into());
        if !valid_schema(&schema) {
            return Err(format!("Invalid shard schema {schema}").into());
        }
        let on_default_server = db_server_id.is_none() || server == default_server;
        let url = if on_default_server {
            default_url.to_owned()
        } else {
            resolve_server_url(&server)?
        };
        let metadata_env = if on_default_server {
            environment.to_owned()
        } else {
            server.clone()
        };
        let jobs_url = (!is_default).then(|| default_url.to_owned());
        targets.push(Target {
            url,
            schema,
            environment: environment.to_owned(),
            metadata_env,
            tag: tag.to_owned(),
            shard_id: Some(id),
            is_default,
            server_id: Some(server),
            jobs_url,
        });
    }
    Ok(targets)
}

async fn lookup_remote_shard(
    default_url: &str,
    server_id: &str,
    schema: &str,
) -> Result<(i64, bool)> {
    let mut conn = PgConnection::connect(default_url).await?;
    let row: Option<(i64, bool)> = sqlx::query_as(
        r#"SELECT id, "default" FROM public.switchman_shards
           WHERE database_server_id = $1
             AND (($2 = 'public' AND (name IS NULL OR name = '' OR name = 'public')) OR name = $2)
           ORDER BY id LIMIT 1"#,
    )
    .bind(server_id)
    .bind(schema)
    .fetch_optional(&mut conn)
    .await?;
    row.ok_or_else(|| format!("Shard {server_id}:{schema} not found in switchman_shards").into())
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
    let explicit_schemas: Vec<_> = args.collect();
    let mut schemas = explicit_schemas.clone();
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
        || schemas.iter().any(|s| !valid_schema(s))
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
    let multi = explicit_schemas.is_empty()
        && matches!(tag.as_str(), "all" | "predeploy" | "postdeploy")
        && (env::var("DATABASE_SERVER").is_ok_and(|s| !s.is_empty())
            || env::var("SHARD").is_ok_and(|s| !s.is_empty())
            || env::var("CANVAS_ALL_SHARDS").is_ok_and(|s| s == "1" || s == "true"));
    if multi {
        for target in discover_targets(&url, &environment, &tag).await? {
            if let (Some(id), Some(server)) = (target.shard_id, target.server_id.as_deref()) {
                println!("{id}: {server}:{}", target.schema);
            }
            migrate(&target).await?;
        }
        return Ok(());
    }
    let default_url = env::var("CANVAS_DEFAULT_DATABASE_URL")
        .ok()
        .filter(|s| !s.is_empty());
    let server_id = env::var("CANVAS_DATABASE_SERVER_ID")
        .ok()
        .filter(|s| !s.is_empty());
    for schema in schemas {
        let target = if let Some(default_url) = &default_url {
            let sid = server_id
                .as_deref()
                .ok_or("CANVAS_DATABASE_SERVER_ID required with CANVAS_DEFAULT_DATABASE_URL")?;
            let (shard_id, is_default) = lookup_remote_shard(default_url, sid, &schema).await?;
            Target {
                url: url.clone(),
                schema,
                environment: environment.clone(),
                metadata_env: if is_default {
                    environment.clone()
                } else {
                    sid.to_owned()
                },
                tag: tag.clone(),
                shard_id: Some(shard_id),
                is_default,
                server_id: Some(sid.to_owned()),
                jobs_url: (!is_default).then(|| default_url.clone()),
            }
        } else {
            let is_default = schema == "public";
            Target {
                url: url.clone(),
                schema,
                environment: environment.clone(),
                metadata_env: environment.clone(),
                tag: tag.clone(),
                shard_id: None,
                is_default,
                server_id: server_id.clone(),
                jobs_url: (!is_default).then(|| url.clone()),
            }
        };
        migrate(&target).await?;
    }
    Ok(())
}
