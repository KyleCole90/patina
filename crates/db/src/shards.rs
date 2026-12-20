//! Switchman reads return ids relative to the default shard. Keep foreign
//! ids global through lookup, policy and rendering. Localizing them in a
//! handler would conflate e.g. two accounts with the same primary key.

use std::sync::{Arc, Mutex};

use canvas_core::id::{GlobalId, IDS_PER_SHARD};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;

use crate::DbConfig;

#[derive(Clone)]
pub struct Shards {
    pool: PgPool,
    login: PgPool,
    // Bound the cache even when requests name arbitrary sets of shards.
    last: Arc<Mutex<Option<Selection>>>,
}

struct Selection {
    default: i64,
    schemas: Vec<(i64, String, i64)>,
    pool: PgPool,
}

impl Shards {
    pub async fn connect(cfg: &DbConfig) -> Result<Shards, sqlx::Error> {
        // CANVAS_DB_POOL sizes the default pool (the bench tunes it)
        let size = std::env::var("CANVAS_DB_POOL").ok().and_then(|v| v.parse().ok()).unwrap_or(10);
        let pool = PgPoolOptions::new()
            .max_connections(size)
            .connect(&cfg.url)
            .await?;
        Ok(Self::from_default_pool(pool))
    }

    pub fn from_default_pool(pool: PgPool) -> Shards {
        Shards { login: pool.clone(), pool, last: Arc::default() }
    }

    pub fn default_pool(&self) -> &PgPool {
        &self.pool
    }

    /// The original login connection pool, without temporary request views.
    pub fn login_pool(&self) -> &PgPool {
        &self.login
    }

    fn with_views(&self, pool: PgPool) -> Self {
        Self { pool, login: self.login.clone(), last: Arc::default() }
    }

    /// Build a read scope including the requested schemas and the default
    /// shard (login, site admin, domain root). Recheck registration and
    /// namespace OIDs every request: specs drop and recreate shard schemas.
    /// Only connections in this pool see the temporary, read-only views.
    pub async fn including(&self, ids: &[i64]) -> Result<Option<Self>, sqlx::Error> {
        if ids.is_empty() {
            return Ok(None);
        }
        let schemas: Vec<(i64, String, i64)> = sqlx::query_as(
            r#"WITH requested AS (
                  SELECT s.id, s.name, CASE WHEN s.database_server_id IS DISTINCT FROM d.database_server_id
                            AND s.database_server_id <> $2 THEN s.database_server_id END AS server
                    FROM public.switchman_shards s
                    LEFT JOIN public.switchman_shards d ON d."default"
                   WHERE NOT s."default" AND s.id = ANY($1)
               )
               SELECT s.id, n.nspname::text, n.oid::bigint
                 FROM requested s JOIN pg_namespace n ON n.nspname::text =
                      CASE WHEN s.server IS NULL THEN s.name ELSE 'canvas_fdw_' || s.id END
                WHERE n.nspname <> 'public' AND (s.server IS NULL OR EXISTS (
                    SELECT 1 FROM pg_class c JOIN pg_foreign_table f ON f.ftrelid = c.oid
                    JOIN pg_foreign_server fs ON fs.oid = f.ftserver
                    WHERE c.relnamespace = n.oid AND c.relname = 'accounts' AND fs.srvname = s.server
                      AND ('schema_name=' || coalesce(s.name, 'public')) = ANY(f.ftoptions)
                )) ORDER BY s.id"#,
        ).bind(ids).bind(local_server()).fetch_all(&self.pool).await?;
        if schemas.is_empty() {
            return Ok(None);
        }
        let default = default_shard_id(&self.pool).await?;
        let mut last = self.last.lock().unwrap();
        if let Some(cached) = last.as_ref()
            && cached.default == default && cached.schemas == schemas
        {
            return Ok(Some(self.with_views(cached.pool.clone())));
        }
        let selected: Vec<i64> = schemas.iter().map(|s| s.0).collect();
        let names: Vec<String> = schemas.iter().map(|s| s.1.clone()).collect();
        let pool = PgPoolOptions::new()
            .max_connections(4)
            .after_connect(move |conn, _| {
                let selected = selected.clone();
                let names = names.clone();
                Box::pin(async move {
                    let views: Vec<String> = sqlx::query_scalar(include_str!("shard_views.sql"))
                        .bind(&selected)
                        .bind(IDS_PER_SHARD)
                        .bind(default)
                        .bind(names)
                        .fetch_all(&mut *conn).await?;
                    // Only allow a remote lookup on connections that carry
                    // the matching projections, never on public shadow rows.
                    sqlx::query("SELECT set_config('canvas.read_shards', $1::bigint[]::text, false)")
                        .bind(&selected).execute(&mut *conn).await?;
                    if !views.is_empty() {
                        let batch = views.join("\n");
                        sqlx::Executor::execute(&mut *conn, batch.as_str()).await?;
                    }
                    Ok(())
                })
            })
            .connect_lazy_with((*self.pool.connect_options()).clone());
        *last = Some(Selection { default, schemas, pool: pool.clone() });
        Ok(Some(self.with_views(pool)))
    }
}

/// The id of the `switchman_shards` row marked default, or 0 without one.
/// Global ids are `shard * 10^13 + local id`.
pub async fn default_shard_id(pool: &PgPool) -> Result<i64, sqlx::Error> {
    let id: Option<i64> =
        sqlx::query_scalar("SELECT id FROM public.switchman_shards WHERE \"default\" LIMIT 1")
            .fetch_optional(pool)
            .await?;
    Ok(id.unwrap_or(0))
}

/// Where Switchman's `Shard.local_id_for` puts an id a request names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Home {
    /// A local id, or a global id on the default shard (as its local id).
    Default(i64),
    /// A global id on another shard that exists.
    Other,
    /// A global id whose shard doesn't exist: `relative_id_for` leaves it
    /// whole, and it matches no row.
    Nowhere,
}

pub async fn home(pool: &PgPool, id: i64) -> Result<Home, sqlx::Error> {
    let gid = GlobalId(id.abs());
    if gid.shard() == 0 {
        return Ok(Home::Default(id));
    }
    let default: Option<bool> = sqlx::query_scalar("SELECT \"default\" FROM public.switchman_shards WHERE id = $1")
        .bind(gid.shard())
        .fetch_optional(pool)
        .await?;
    Ok(match default {
        None => Home::Nowhere,
        Some(true) => Home::Default(id.signum() * gid.local()),
        Some(false) => Home::Other,
    })
}

/// Shard.relative_id_for in the request's default-relative read scope.
pub async fn relative_id(pool: &PgPool, id: i64) -> Result<Option<i64>, sqlx::Error> {
    match home(pool, id).await? {
        Home::Default(local) => Ok(Some(local)),
        Home::Nowhere => Ok(None),
        Home::Other => {
            let selected: bool = sqlx::query_scalar(
                "SELECT COALESCE($1 = ANY(current_setting('canvas.read_shards', true)::bigint[]), false)",
            ).bind(GlobalId(id).shard()).fetch_one(pool).await?;
            Ok(selected.then_some(id))
        }
    }
}

/// The `switchman_shards` row marked default, for `Shard#as_json`.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ShardRow {
    pub id: i64,
    pub name: Option<String>,
    pub database_server_id: Option<String>,
    pub settings: Option<String>,
    pub delayed_jobs_shard_id: Option<i64>,
    pub created_at: chrono::NaiveDateTime,
    pub updated_at: chrono::NaiveDateTime,
    pub block_stranded: Option<bool>,
    pub jobs_held: Option<bool>,
    pub migrate_from_delayed_jobs_shard_id: Option<i64>,
}

pub async fn default_shard_row(pool: &PgPool) -> Result<Option<ShardRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, database_server_id, settings, delayed_jobs_shard_id, created_at, updated_at,
                block_stranded, jobs_held, migrate_from_delayed_jobs_shard_id
           FROM public.switchman_shards WHERE \"default\" LIMIT 1",
    )
    .fetch_optional(pool)
    .await
}

pub fn local_server() -> String {
    std::env::var("CANVAS_DATABASE_SERVER_ID")
        .or_else(|_| std::env::var("RAILS_ENV")).unwrap_or_else(|_| "test".into())
}

/// SQL for the namespace that the `switchman_shards` row `sh` reads from on
/// the login server: its own schema, or `canvas_fdw_<id>` (postgres_fdw) when
/// it lives on another database server, as `Shards::including` resolves it.
/// `server` is the placeholder bound to `local_server()`.
pub fn shard_schema_name_sql(sh: &str, server: &str) -> String {
    format!(
        r#"CASE WHEN {sh}.database_server_id IS DISTINCT FROM
                      (SELECT d.database_server_id FROM public.switchman_shards d WHERE d."default")
                   AND {sh}.database_server_id <> {server}
              THEN 'canvas_fdw_' || {sh}.id ELSE {sh}.name END"#
    )
}

/// Remote `database_server_id`s configured via `CANVAS_DATABASE_URL_<server>`.
pub fn configured_remote_servers() -> Vec<String> {
    std::env::vars()
        .filter_map(|(k, v)| {
            if v.trim().is_empty() {
                return None;
            }
            k.strip_prefix("CANVAS_DATABASE_URL_").map(str::to_owned)
        })
        .collect()
}

/// Resolve a `PgPool` scoped to `shard_id` (server + `search_path`). Returns
/// `Ok(None)` when `shard_id` is the default shard so callers reuse `pool`.
pub async fn shard_pool(pool: &PgPool, shard_id: i64) -> Result<Option<PgPool>, sqlx::Error> {
    let row: Option<(bool, Option<String>, String)> = sqlx::query_as(
        r#"SELECT s."default",
                  CASE WHEN NOT s."default" AND s.database_server_id IS DISTINCT FROM d.database_server_id
                        AND s.database_server_id <> $2 THEN s.database_server_id END,
                  CASE WHEN s."default" THEN 'public' ELSE coalesce(s.name, 'public') END
             FROM public.switchman_shards s
             LEFT JOIN public.switchman_shards d ON d."default"
            WHERE s.id = $1"#,
    )
    .bind(shard_id)
    .bind(local_server())
    .fetch_optional(pool)
    .await?;
    let Some((is_default, server, schema)) = row else {
        return Ok(None);
    };
    if is_default {
        return Ok(None);
    }
    if server.is_none() && schema == "public" {
        return Ok(None);
    }
    static SHARD_POOLS: std::sync::LazyLock<Mutex<std::collections::HashMap<(i64, Option<String>, String), PgPool>>> =
        std::sync::LazyLock::new(Default::default);
    let cache_key = (shard_id, server.clone(), schema.clone());
    if let Some(cached) = SHARD_POOLS.lock().unwrap().get(&cache_key) {
        return Ok(Some(cached.clone()));
    }
    let connect_opts = if let Some(ref srv) = server {
        let key = format!("CANVAS_DATABASE_URL_{srv}");
        let url = std::env::var(&key)
            .map_err(|_| sqlx::Error::Configuration(format!("missing {key}").into()))?;
        url.parse::<sqlx::postgres::PgConnectOptions>()?
    } else {
        (*pool.connect_options()).clone()
    };
    let schema_for_conn = schema.clone();
    let built = PgPoolOptions::new()
        .max_connections(4)
        .after_connect(move |conn, _| {
            let schema = schema_for_conn.clone();
            Box::pin(async move {
                sqlx::query_scalar::<_, String>(
                    "SELECT set_config('search_path', quote_ident(nspname) || ', pg_temp', false)
                       FROM pg_namespace WHERE nspname::text = $1",
                )
                .bind(&schema)
                .fetch_one(&mut *conn)
                .await?;
                Ok(())
            })
        })
        .connect_lazy_with(connect_opts);
    SHARD_POOLS.lock().unwrap().insert(cache_key, built.clone());
    Ok(Some(built))
}

type Transaction = sqlx::Transaction<'static, sqlx::Postgres>;

/// Switchman resolves database_server_id against database.yml, never as a
/// hostname or URL supplied by the request. Rust uses one URL per server.
/// Only configured servers can enter this process-wide pool registry.
fn server_pool(pool: &PgPool, server: Option<&str>) -> Result<PgPool, sqlx::Error> {
    let Some(server) = server else { return Ok(pool.clone()) };
    static SERVERS: std::sync::LazyLock<Mutex<std::collections::HashMap<String, PgPool>>> =
        std::sync::LazyLock::new(Default::default);
    let mut servers = SERVERS.lock().unwrap();
    if let Some(remote) = servers.get(server) {
        return Ok(remote.clone());
    }
    let key = format!("CANVAS_DATABASE_URL_{server}");
    let url = std::env::var(&key)
        .map_err(|_| sqlx::Error::Configuration(format!("missing {key}").into()))?;
    let remote = PgPoolOptions::new().max_connections(4).connect_lazy(&url)?;
    servers.insert(server.to_owned(), remote.clone());
    Ok(remote)
}

async fn destination(pool: &PgPool, id: Option<i64>) -> Result<(PgPool, String), sqlx::Error> {
    let (server, schema): (Option<String>, String) = match id {
        Some(id) => sqlx::query_as(
            r#"SELECT CASE WHEN NOT s."default" AND s.database_server_id IS DISTINCT FROM d.database_server_id
                            AND s.database_server_id <> $2 THEN s.database_server_id END,
                      CASE WHEN s."default" THEN 'public' ELSE coalesce(s.name, 'public') END
                 FROM public.switchman_shards s
                 LEFT JOIN public.switchman_shards d ON d."default"
                WHERE s.id = $1"#,
        ).bind(id).bind(local_server())
            .fetch_one(pool).await?,
        None => (None, "public".into()),
    };
    Ok((server_pool(pool, server.as_deref())?, schema))
}

/// A course save spans multiple transactions. Keep the callbacks on the
/// same server and schema, with IDs relative to that database.
pub struct ActiveShard {
    pub pool: PgPool,
    pub id: i64,
    login: i64,
}

impl ActiveShard {
    pub async fn for_parent(pool: &PgPool, parent: i64) -> Result<Self, sqlx::Error> {
        let id = GlobalId(parent).shard();
        if id == 0 {
            return Ok(Self { pool: pool.clone(), id, login: 0 });
        }
        let login = default_shard_id(pool).await?;
        if login == 0 {
            return Err(sqlx::Error::RowNotFound);
        }
        let pool = match shard_pool(pool, id).await? {
            Some(p) => p,
            None => {
                let (server, schema) = destination(pool, Some(id)).await?;
                if schema == "public" {
                    server
                } else {
                    PgPoolOptions::new().max_connections(4).after_connect(move |conn, _| {
                        let schema = schema.clone();
                        Box::pin(async move {
                            sqlx::query_scalar::<_, String>(
                                "SELECT set_config('search_path', quote_ident(nspname) || ', pg_temp', false)
                                   FROM pg_namespace WHERE nspname::text = $1",
                            ).bind(schema).fetch_one(conn).await?;
                            Ok(())
                        })
                    }).connect_lazy_with((*server.connect_options()).clone())
                }
            }
        };
        Ok(Self { pool, id, login })
    }

    pub fn login_id(&self) -> i64 {
        self.login
    }

    pub fn stored(&self, id: i64) -> Result<i64, sqlx::Error> {
        relative_to(id, self.login, self.id)
    }

    pub fn returned(&self, id: i64) -> Result<i64, sqlx::Error> {
        relative_to(id, self.id, self.login)
    }
}

/// Put the connection's active schema ahead of `pg_temp` for the current
/// transaction so unqualified writes never hit request projection views while
/// preserving an already-selected shard schema (e.g. from `shard_pool`).
pub async fn pin_search_path(conn: &mut sqlx::PgConnection) -> Result<(), sqlx::Error> {
    sqlx::query_scalar::<_, String>(
        "SELECT set_config('search_path', quote_ident(COALESCE((current_schemas(false))[1], 'public')) || ', pg_temp', true)",
    )
    .fetch_one(conn)
    .await?;
    Ok(())
}

/// Begin a transaction with the active schema ahead of `pg_temp`.
/// Only swaps to `BASE_WRITE_POOL` when `pool` is a request projection-view pool
/// (`canvas.read_shards` set); explicit shard pools (`ActiveShard::pool`, `shard_pool`)
/// stay on their own server and schema.
pub async fn begin_write(pool: &PgPool) -> Result<Transaction, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let (has_views, _): (bool, String) = sqlx::query_as(
        "SELECT COALESCE(current_setting('canvas.read_shards', true), '') <> '',
                set_config('search_path', quote_ident(COALESCE((current_schemas(false))[1], 'public')) || ', pg_temp', true)",
    )
    .fetch_one(&mut *tx)
    .await?;
    if has_views {
        if let Ok(base) = BASE_WRITE_POOL.try_with(Clone::clone) {
            tx.rollback().await?;
            let mut base_tx = base.begin().await?;
            pin_search_path(&mut base_tx).await?;
            return Ok(base_tx);
        }
    }
    Ok(tx)
}

/// A write transaction on `parent`'s shard in which unqualified table names
/// resolve to views keyed relative to the login shard, like the request's
/// read views; their triggers store keys and asset strings relative to the
/// shard. Code written against login-relative ids writes a remote shard as
/// is. Same as `begin_write` when `parent` is on the login shard.
pub async fn begin_translated(pool: &PgPool, parent: i64) -> Result<Transaction, sqlx::Error> {
    let active = GlobalId(parent).shard();
    let login = if active == 0 { 0 } else { default_shard_id(pool).await? };
    if active == 0 || active == login {
        return begin_write(pool).await;
    }
    if login == 0 {
        return Err(sqlx::Error::RowNotFound);
    }
    let (server, schema) = destination(pool, Some(active)).await?;
    let state = "SELECT COALESCE(current_setting('canvas.write_views', true), ''),
                        COALESCE(current_setting('canvas.read_shards', true), '') <> ''";
    let mut tx = server.begin().await?;
    let (mut have, reads): (String, bool) = sqlx::query_as(state).fetch_one(&mut *tx).await?;
    if reads {
        // A shard on the login server: never replace the request
        // connection's read views with write views.
        tx.rollback().await?;
        let base = BASE_WRITE_POOL.try_with(Clone::clone)
            .map_err(|_| sqlx::Error::Protocol("no base write pool for a translated write".into()))?;
        tx = base.begin().await?;
        (have, _) = sqlx::query_as::<_, (String, bool)>(state).fetch_one(&mut *tx).await?;
    }
    let tag = format!("{schema}:{active}:{login}");
    if have != tag {
        // Fully qualified defaults in the generated DDL.
        sqlx::query("SET LOCAL search_path = pg_catalog").execute(&mut *tx).await?;
        sqlx::Executor::execute(&mut *tx, include_str!("shard_write_functions.sql")).await?;
        let ddl: Vec<String> = sqlx::query_scalar(include_str!("shard_write_views.sql"))
            .bind(&schema)
            .bind(IDS_PER_SHARD)
            .bind(active)
            .bind(login)
            .fetch_all(&mut *tx)
            .await?;
        sqlx::Executor::execute(&mut *tx, ddl.join("\n").as_str()).await?;
        sqlx::query("SELECT set_config('canvas.write_views', $1, false)").bind(&tag).execute(&mut *tx).await?;
    }
    sqlx::query_scalar::<_, String>(
        "SELECT set_config('search_path', 'pg_temp, ' || quote_ident(nspname), true)
           FROM pg_namespace WHERE nspname::text = $1",
    ).bind(&schema).fetch_one(&mut *tx).await?;
    Ok(tx)
}

/// Inside a `begin_translated` transaction, switch to the shard's own tables
/// and return `id` stored relative to the shard plus the search_path to
/// restore: versions serialize a record the way Switchman stores it.
/// `None` (nothing switched) outside a translated transaction.
pub async fn untranslated(conn: &mut sqlx::PgConnection, id: i64) -> Result<Option<(i64, String)>, sqlx::Error> {
    let (tag, path): (String, String) = sqlx::query_as(
        "SELECT COALESCE(current_setting('canvas.write_views', true), ''), current_setting('search_path')",
    ).fetch_one(&mut *conn).await?;
    let mut parts = tag.splitn(3, ':');
    let (Some(schema), Some(active), Some(login)) = (parts.next(), parts.next(), parts.next()) else {
        return Ok(None);
    };
    if !path.starts_with("pg_temp, ") {
        return Ok(None);
    }
    let parse = |v: &str| v.parse::<i64>().map_err(|e| sqlx::Error::Decode(e.into()));
    let local = relative_to(id, parse(login)?, parse(active)?)?;
    sqlx::query_scalar::<_, String>(
        "SELECT set_config('search_path', quote_ident(nspname) || ', pg_temp', true)
           FROM pg_namespace WHERE nspname::text = $1",
    ).bind(schema).fetch_one(&mut *conn).await?;
    Ok(Some((local, path)))
}

/// Undo [`untranslated`].
pub async fn retranslate(conn: &mut sqlx::PgConnection, path: &str) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT set_config('search_path', $1, true)").bind(path).execute(conn).await?;
    Ok(())
}

/// `begin_translated` on the shard of the first non-login-shard id in `ids`.
pub async fn begin_translated_any(pool: &PgPool, ids: &[i64]) -> Result<Transaction, sqlx::Error> {
    let parent = ids.iter().copied().find(|&id| GlobalId(id).shard() != 0).unwrap_or(0);
    begin_translated(pool, parent).await
}

tokio::task_local! {
    /// Clean base login-server pool (without `pg_temp.*` projection views)
    /// bound around sharded HTTP requests so default-shard `WriteScope`
    /// transactions never trip Postgres triggers whose `SET search_path TO public`
    /// implicitly resolves `pg_temp` ahead of `public`.
    static BASE_WRITE_POOL: PgPool;
}

/// Bind `base` as the clean default-shard write pool for `f`.
pub async fn with_base_write_pool<F: std::future::Future>(base: PgPool, f: F) -> F::Output {
    BASE_WRITE_POOL.scope(base, f).await
}

/// Resolve the registry on the login server *before* starting a transaction.
/// Explicitly put pg_temp last so request projection views cannot hide
/// writable tables, and never fall through to public for a missing schema.
async fn transaction(pool: &PgPool, id: Option<i64>, read_only: bool) -> Result<Transaction, sqlx::Error> {
    if id.is_none() {
        if !read_only {
            // A local ID can belong to an explicit job shard. Only a
            // projection pool needs the request's base write connection.
            return begin_write(pool).await;
        }
        let mut tx = pool.begin().await?;
        sqlx::query("SET TRANSACTION READ ONLY").execute(&mut *tx).await?;
        pin_search_path(&mut tx).await?;
        return Ok(tx);
    }
    let (server, schema) = destination(pool, id).await?;
    let mut tx = server.begin().await?;
    if read_only {
        sqlx::query("SET TRANSACTION READ ONLY").execute(&mut *tx).await?;
    }
    sqlx::query_scalar::<_, String>(
        "SELECT set_config('search_path', quote_ident(nspname) || ', pg_temp', true)
           FROM pg_namespace WHERE nspname::text = $1",
    ).bind(schema).fetch_one(&mut *tx).await?;
    Ok(tx)
}

pub async fn read_on(pool: &PgPool, id: Option<i64>) -> Result<Transaction, sqlx::Error> {
    transaction(pool, id, true).await
}

/// Own a write transaction on the shard of the parent record. Inputs and
/// returned IDs in the web layer remain relative to the login shard.
pub struct WriteScope {
    pub tx: Transaction,
    login: i64,
    active: i64,
}

impl WriteScope {
    pub async fn for_parent(pool: &PgPool, parent: i64) -> Result<Self, sqlx::Error> {
        let active = GlobalId(parent).shard();
        let (login, target) = if active == 0 {
            (0, None)
        } else {
            let login = default_shard_id(pool).await?;
            if login == 0 {
                return Err(sqlx::Error::RowNotFound);
            }
            (login, Some(active))
        };
        let tx = transaction(pool, target, false).await?;
        Ok(Self { tx, login, active })
    }

    pub async fn for_shard(pool: &PgPool, shard_id: i64) -> Result<Self, sqlx::Error> {
        let login = default_shard_id(pool).await?;
        if shard_id == 0 || shard_id == login {
            let tx = transaction(pool, None, false).await?;
            return Ok(Self { tx, login: 0, active: 0 });
        }
        if login == 0 {
            return Err(sqlx::Error::RowNotFound);
        }
        let tx = transaction(pool, Some(shard_id), false).await?;
        Ok(Self { tx, login, active: shard_id })
    }

    pub async fn for_any(pool: &PgPool, ids: &[i64]) -> Result<Self, sqlx::Error> {
        let parent = ids.iter().copied().find(|&id| GlobalId(id).shard() != 0).unwrap_or(0);
        Self::for_parent(pool, parent).await
    }

    pub fn active_shard(&self) -> i64 {
        self.active
    }

    pub fn login_shard(&self) -> i64 {
        self.login
    }

    pub fn stored(&self, id: i64) -> Result<i64, sqlx::Error> {
        relative_to(id, self.login, self.active)
    }

    /// An asset string (`course_<id>`) as Switchman stores it on this shard.
    pub fn stored_code(&self, code: &str) -> String {
        match code.rsplit_once('_') {
            Some((kind, id)) => match id.parse::<i64>() {
                Ok(id) => self.stored(id).map_or_else(|_| code.to_owned(), |id| format!("{kind}_{id}")),
                Err(_) => code.to_owned(),
            },
            None => code.to_owned(),
        }
    }

    pub fn stored_opt(&self, id: Option<i64>) -> Result<Option<i64>, sqlx::Error> {
        id.map(|v| self.stored(v)).transpose()
    }

    pub fn stored_slice(&self, ids: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
        ids.iter().map(|&v| self.stored(v)).collect()
    }

    pub fn returned(&self, id: i64) -> Result<i64, sqlx::Error> {
        relative_to(id, self.active, self.login)
    }

    pub fn returned_opt(&self, id: Option<i64>) -> Result<Option<i64>, sqlx::Error> {
        id.map(|v| self.returned(v)).transpose()
    }

    pub fn returned_slice(&self, ids: Vec<i64>) -> Result<Vec<i64>, sqlx::Error> {
        ids.into_iter().map(|v| self.returned(v)).collect()
    }

    /// Rewrite integer `id:` and `*_id:` values inside Ruby YAML (e.g.
    /// `stream_items.data`) from login-shard coordinates to `self.active`.
    pub fn localize_yaml_ids(&self, yaml: &str) -> String {
        if self.active == self.login {
            return yaml.to_owned();
        }
        let mut out = String::with_capacity(yaml.len());
        for line in yaml.split_inclusive('\n') {
            let (body, nl) = match line.strip_suffix('\n') {
                Some(b) => (b, "\n"),
                None => (line, ""),
            };
            if let Some((key_part, val_part)) = body.split_once(": ") {
                let key = key_part.trim_start().trim_start_matches("- ");
                let is_id_key = key == "id" || key.ends_with("_id");
                if is_id_key {
                    if let Ok(raw) = val_part.trim().parse::<i64>() {
                        if let Ok(stored) = self.stored(raw) {
                            out.push_str(key_part);
                            out.push_str(": ");
                            out.push_str(&stored.to_string());
                            out.push_str(nl);
                            continue;
                        }
                    }
                }
            }
            out.push_str(line);
        }
        out
    }
}

/// Convert a default-shard-relative `id` to the active shard owning `parent`.
pub async fn relative_id_for_parent(pool: &PgPool, id: i64, parent: i64) -> Result<i64, sqlx::Error> {
    let login = crate::default_shard_id(pool).await?;
    let active = match GlobalId(parent).shard() {
        0 => login,
        s => s,
    };
    relative_to(id, login, active)
}

/// Translate a Switchman key between two active shards. Already-global
/// references to a third shard are unchanged.
pub fn relative_to(id: i64, source: i64, target: i64) -> Result<i64, sqlx::Error> {
    let global = id / IDS_PER_SHARD;
    if global != 0 {
        return Ok(if global.unsigned_abs() == target as u64 { id % IDS_PER_SHARD } else { id });
    }
    if source == target || id == 0 {
        return Ok(id);
    }
    source.checked_mul(IDS_PER_SHARD)
        .and_then(|base| base.checked_add(id.abs()))
        .map(|value| value * id.signum())
        .ok_or_else(|| sqlx::Error::Protocol("Switchman ID out of range".into()))
}

/// The value Switchman stores for login-relative `id` in a row on the shard
/// that holds login-relative `home`. Rails sorts shard-local queries by it.
pub fn stored_key(id: i64, login: i64, home: i64) -> i64 {
    let shard = match GlobalId(home).shard() {
        0 => login,
        s => s,
    };
    relative_to(id, login, shard).unwrap_or(id)
}

/// Rewrite integer `id:` and `*_id:` values in Ruby YAML stored on the
/// shard holding login-relative `home` to login-relative ids, as Switchman
/// reads a version's attributes back under the login shard. Keys in
/// `keep_raw` stay as stored.
pub fn yaml_ids_from_home(yaml: &str, login: i64, home: i64, keep_raw: &[&str]) -> String {
    let shard = GlobalId(home).shard();
    if shard == 0 || shard == login {
        return yaml.to_owned();
    }
    let mut out = String::with_capacity(yaml.len());
    for line in yaml.split_inclusive('\n') {
        let body = line.strip_suffix('\n').unwrap_or(line);
        if let Some((key_part, val_part)) = body.split_once(": ") {
            let key = key_part.trim_start().trim_start_matches("- ");
            if (key == "id" || key.ends_with("_id")) && !keep_raw.contains(&key) {
                if let Ok(raw) = val_part.trim().parse::<i64>() {
                    if let Ok(id) = relative_to(raw, shard, login) {
                        out.push_str(key_part);
                        out.push_str(": ");
                        out.push_str(&id.to_string());
                        out.push_str(&line[body.len()..]);
                        continue;
                    }
                }
            }
        }
        out.push_str(line);
    }
    out
}

/// SQL for [`stored_key`] of login-relative column `col`, so `ORDER BY`
/// on a row set from `home`'s shard matches Rails' shard-local order.
pub fn stored_key_sql(col: &str, login: i64, home: i64) -> String {
    let shard = match GlobalId(home).shard() {
        0 => login,
        s => s,
    };
    if shard == login {
        return col.to_string();
    }
    let n = IDS_PER_SHARD;
    format!(
        "(CASE WHEN {col} / {n} = {shard} THEN {col} % {n} \
         WHEN {col} / {n} = 0 THEN {base} + {col} ELSE {col} END)",
        base = login * n
    )
}

/// Convert an active-shard-relative ID to its global Switchman ID without
/// double-shifting IDs that are already global (belonging to another shard).
pub fn global_id(shard_id: i64, id: i64) -> i64 {
    if shard_id == 0 || id == 0 || id / IDS_PER_SHARD != 0 {
        id
    } else {
        id.signum() * (shard_id * IDS_PER_SHARD + id.abs())
    }
}

/// Group IDs by their Switchman shard while preserving order within each shard.
pub fn group_by_shard(ids: &[i64]) -> Vec<(i64, Vec<i64>)> {
    let mut groups: Vec<(i64, Vec<i64>)> = Vec::new();
    for &id in ids {
        let shard = GlobalId(id).shard();
        if let Some((_, list)) = groups.iter_mut().find(|(s, _)| *s == shard) {
            list.push(id);
        } else {
            groups.push((shard, vec![id]));
        }
    }
    groups
}

/// SwitchmanInstJobs resolves the default shard's explicit destination
/// first, then the first configured job shard, then the default itself.
pub async fn job_transaction(pool: &PgPool) -> Result<sqlx::Transaction<'static, sqlx::Postgres>, sqlx::Error> {
    let id: Option<i64> = sqlx::query_scalar(
        r#"SELECT delayed_jobs_shard_id FROM public.switchman_shards
           WHERE delayed_jobs_shard_id IS NOT NULL
           ORDER BY "default" DESC, delayed_jobs_shard_id LIMIT 1"#,
    ).fetch_optional(pool).await?;
    transaction(pool, id, false).await
}

#[cfg(test)]
#[path = "shard_gate.rs"]
mod shard_gate;
