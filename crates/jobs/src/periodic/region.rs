//! Switchman `DatabaseServer.send_in_each_region` and
//! `PeriodicJobs.with_each_shard_by_database_in_region`
//! (config/initializers/switchman.rb and periodic_jobs.rb).
//!
//! Open-source Canvas leaves `Canvas.region` (and so `Switchman.region`)
//! nil, which makes `Shard.in_current_region` every shard. Regions only
//! decide which jobs `send_in_each_region` enqueues on other servers.
use std::collections::HashSet;

use chrono::{NaiveDateTime, TimeDelta};

use crate::db_config::DatabaseYml;
use crate::queue::{EnqueueError, Strand};
use crate::ruby::{self, PerformableMethod, RubyJob, RubyOptions, RubyValue as R, Sender};
use crate::worker::{Env, JobError};

fn database_yml(local: bool) -> Option<DatabaseYml> {
    let rails_env = std::env::var("RAILS_ENV").unwrap_or_else(|_| if local { "test" } else { "production" }.into());
    DatabaseYml::load_default(&rails_env).ok().flatten()
}

fn rails_env(local: bool) -> String {
    std::env::var("RAILS_ENV").unwrap_or_else(|_| if local { "test" } else { "production" }.into())
}

fn enqueue_error(e: EnqueueError) -> JobError {
    match e {
        EnqueueError::Db(e) => JobError::from(e),
        EnqueueError::Invalid(message) => JobError::new(message),
    }
}

/// The shards of other regions that `send_in_each_region` enqueues on, and
/// whether the current region runs inline.
pub struct Plan {
    pub inline: bool,
    remote: Vec<i64>,
}

/// `DatabaseServer.send_in_each_region`'s choice of regions. Without any
/// configured region the method runs inline; otherwise the current region
/// runs inline unless `run_current_region_asynchronously`, and every other
/// region gets one job on its first server's first shard.
pub async fn plan(env: &Env<'_>, run_current_region_asynchronously: bool) -> Result<Plan, sqlx::Error> {
    let Some(yml) = database_yml(env.local).filter(|y| y.servers.values().any(|s| s.region.is_some())) else {
        return Ok(Plan { inline: true, remote: vec![] });
    };
    let login = env.login_pool();
    let mut regions: HashSet<Option<String>> = HashSet::new();
    let inline = !run_current_region_asynchronously;
    if inline {
        let current = env.current_shard_id().await?;
        let server: Option<String> =
            sqlx::query_scalar("SELECT database_server_id FROM public.switchman_shards WHERE id=$1")
                .bind(current)
                .fetch_optional(&login)
                .await?
                .flatten();
        let server = server.unwrap_or_else(|| rails_env(env.local));
        regions.insert(yml.region_for(&server).map(str::to_owned));
    }
    let mut remote = vec![];
    for name in &yml.order {
        let Some(region) = yml.region_for(name) else { continue };
        if regions.contains(&Some(region.to_owned())) {
            continue;
        }
        let first: Option<i64> =
            sqlx::query_scalar("SELECT min(id) FROM public.switchman_shards WHERE database_server_id=$1")
                .bind(name)
                .fetch_one(&login)
                .await?;
        let Some(first) = first else { continue };
        regions.insert(Some(region.to_owned()));
        remote.push(first);
    }
    Ok(Plan { inline, remote })
}

impl Plan {
    /// `db.shards.first.activate { klass.delay(**enqueue_args).method }` for
    /// each other region.
    /// `klass.delay(**opts).method` on each remote region's first shard.
    /// Rails' test env records the class sender.
    pub async fn enqueue(&self, env: &Env<'_>, call: PerformableMethod, opts: &RubyOptions) -> Result<(), JobError> {
        let call = if env.local { call.sender(Sender::SameClass) } else { call };
        let job = &RubyJob::PerformableMethod(call);
        for &shard in &self.remote {
            let opts = RubyOptions { shard_id: Some(shard), ..opts.clone() };
            let mut tx = env.job_tx().await?;
            ruby::enqueue(&mut tx, job, &opts, env.now()).await.map_err(enqueue_error)?;
            tx.commit().await?;
        }
        Ok(())
    }
}

/// One `with_each_shard_by_database` call: the class method each shard's
/// strand runs, its arguments, and the scheduling options.
pub struct FanOut {
    pub class: String,
    pub method: String,
    pub args: Vec<R>,
    /// Seconds; 0 for none.
    pub jitter: i64,
    pub local_offset: bool,
    /// `connection_class: Delayed::Backend::ActiveRecord::AbstractJob`
    /// (`with_each_job_cluster`): one strand per jobs shard.
    pub job_cluster: bool,
}

pub const REGIONAL_TAG: &str = "PeriodicJobs.with_each_shard_by_database_in_region";

impl FanOut {
    /// `with_each_shard_by_database` / `with_each_job_cluster`: this region
    /// inline, then one `PeriodicJobs` job per other region.
    pub async fn send(&self, env: &Env<'_>) -> Result<(), JobError> {
        let plan = plan(env, false).await?;
        if plan.inline {
            self.in_region(env).await?;
        }
        let opts = RubyOptions {
            singleton: Some(format!("periodic:region: {}.{}", self.class, self.method)),
            ..Default::default()
        };
        plan.enqueue(env, self.regional_job(), &opts).await
    }

    fn regional_job(&self) -> PerformableMethod {
        let jitter = if self.jitter > 0 {
            R::Object {
                class: "ActiveSupport::Duration".into(),
                ivars: vec![
                    (R::Str("value".into()), R::Int(self.jitter)),
                    (
                        R::Str("parts".into()),
                        R::Hash(vec![(R::Symbol("minutes".into()), R::Int(self.jitter / 60))]),
                    ),
                ],
            }
        } else {
            R::Nil
        };
        let mut kwargs = vec![
            ("jitter".to_owned(), jitter),
            ("local_offset".to_owned(), R::Bool(self.local_offset)),
        ];
        if self.job_cluster {
            kwargs.push((
                "connection_class".into(),
                R::Class("Delayed::Backend::ActiveRecord::AbstractJob".into()),
            ));
        } else {
            kwargs.push(("connection_class".into(), R::Class("ActiveRecord::Base".into())));
            kwargs.push(("error_callback".into(), R::Nil));
        }
        let mut args = vec![R::Class(self.class.clone()), R::Symbol(self.method.clone())];
        args.extend(self.args.iter().cloned());
        PerformableMethod::on_class("PeriodicJobs", "with_each_shard_by_database_in_region")
            .args(args)
            .kwargs(kwargs)
    }

    /// Parse the `PeriodicJobs.with_each_shard_by_database_in_region` job
    /// another region's `send_in_each_region` enqueued.
    pub fn from_call(call: &crate::registry::Call) -> Result<Self, JobError> {
        let invalid = || JobError::new("Invalid PeriodicJobs.with_each_shard_by_database_in_region arguments");
        let [R::Class(class) | R::Module(class), R::Symbol(method), rest @ ..] = call.args.as_slice() else {
            return Err(invalid());
        };
        let jitter = match call.keyword("jitter") {
            None | Some(R::Nil) => 0,
            Some(R::Int(n)) => *n,
            Some(R::Object { ivars, .. }) => match ivars.iter().find(|(k, _)| matches!(k, R::Str(k) | R::Symbol(k) if k == "value")) {
                Some((_, R::Int(n))) => *n,
                _ => return Err(invalid()),
            },
            _ => return Err(invalid()),
        };
        Ok(Self {
            class: class.clone(),
            method: method.clone(),
            args: rest.to_vec(),
            jitter,
            local_offset: matches!(call.keyword("local_offset"), Some(R::Bool(true))),
            job_cluster: matches!(call.keyword("connection_class"),
                Some(R::Class(c)) if c == "Delayed::Backend::ActiveRecord::AbstractJob"),
        })
    }

    /// `PeriodicJobs.with_each_shard_by_database_in_region`: one strand per
    /// database server for every shard in the (nil, so every) region.
    pub async fn in_region(&self, env: &Env<'_>) -> Result<(), JobError> {
        let login = env.login_pool();
        let local = rails_env(env.local);
        let yml = database_yml(env.local);
        let known = |server: &str| {
            yml.as_ref().is_some_and(|y| y.servers.contains_key(server))
                || server == canvas_db::shards::local_server()
                || canvas_db::shards::configured_remote_servers().iter().any(|s| s == server)
        };
        // Shard.with_each_shard groups by database server, then id.
        let shards: Vec<(i64, String, Option<i64>)> = sqlx::query_as(
            "SELECT id, coalesce(database_server_id, $1), delayed_jobs_shard_id FROM public.switchman_shards
              ORDER BY coalesce(database_server_id, $1), id",
        )
        .bind(&local)
        .fetch_all(&login)
        .await?;
        let jobs_shard: Option<i64> = sqlx::query_scalar(
            r#"SELECT delayed_jobs_shard_id FROM public.switchman_shards WHERE delayed_jobs_shard_id IS NOT NULL
                ORDER BY "default" DESC, delayed_jobs_shard_id LIMIT 1"#,
        )
        .fetch_optional(&login)
        .await?;
        let default_shard = canvas_db::default_shard_id(&login).await?;
        if shards.is_empty() {
            // Switchman::DefaultShard without a switchman_shards row.
            let server = canvas_db::shards::local_server();
            return self.enqueue_on(env, None, &server, &server).await;
        }
        for (id, server, dj) in &shards {
            if !known(server) {
                continue;
            }
            let (target, target_server) = if self.job_cluster {
                let target = dj.or(jobs_shard).unwrap_or(default_shard);
                let target_server = shards
                    .iter()
                    .find(|(s, ..)| *s == target)
                    .map_or_else(|| local.clone(), |(_, server, _)| server.clone());
                (target, target_server)
            } else {
                (*id, server.clone())
            };
            // with_each_shard(exception: error_callback) reports and moves on.
            if let Err(e) = self.enqueue_on(env, Some(target), &target_server, server).await {
                tracing::error!(shard = id, error = %e.message, "periodic fan-out failed");
            }
        }
        Ok(())
    }

    async fn enqueue_on(&self, env: &Env<'_>, shard: Option<i64>, server: &str, clock_server: &str) -> Result<(), JobError> {
        let now = env.now();
        let strand = format!("{}.{}:{server}", self.class, self.method);
        let mut tx = env.job_tx().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(half_md5_as_bigint($1))")
            .bind(&strand)
            .execute(&mut *tx)
            .await?;
        let pending: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM delayed_jobs WHERE strand=$1 AND shard_id IS NOT DISTINCT FROM $2 AND locked_by IS NULL)",
        )
        .bind(&strand)
        .bind(shard)
        .fetch_one(&mut *tx)
        .await?;
        if pending {
            return Ok(());
        }
        let run_at = self.run_at(env, &mut tx, now, clock_server).await?;
        let mut call = PerformableMethod::on_class(&self.class, &self.method).args(self.args.clone());
        if env.local {
            call = call.sender(Sender::SameClass);
        }
        let opts = RubyOptions {
            priority: 40,
            strand: Strand::One(strand),
            run_at: Some(run_at),
            shard_id: shard,
            ..Default::default()
        };
        ruby::enqueue(&mut tx, &RubyJob::PerformableMethod(call), &opts, now)
            .await
            .map_err(enqueue_error)?;
        tx.commit().await?;
        Ok(())
    }

    /// `PeriodicJobs.compute_run_at` with the shard's database server clock.
    async fn run_at(
        &self,
        env: &Env<'_>,
        tx: &mut sqlx::PgConnection,
        now: NaiveDateTime,
        server: &str,
    ) -> Result<NaiveDateTime, JobError> {
        let base = if self.local_offset {
            now + super::database_zone(server, env.local).map_or(TimeDelta::zero(), |zone| super::local_delay(&zone, now))
        } else {
            now
        };
        if self.jitter <= 0 {
            return Ok(base);
        }
        let micros: i64 = sqlx::query_scalar("SELECT ((10 + random() * ($1::bigint - 10)) * 1000000)::bigint")
            .bind(self.jitter)
            .fetch_one(tx)
            .await?;
        Ok(base + TimeDelta::microseconds(micros))
    }
}

/// `DatabaseServer.send_in_each_region(klass, method,
/// { run_current_region_asynchronously: true, singleton: })`. True when
/// no region is configured and the caller runs the method here.
pub async fn send_async(env: &Env<'_>, job: PerformableMethod, singleton: Option<&str>) -> Result<bool, JobError> {
    let plan = plan(env, true).await?;
    if plan.inline {
        return Ok(true);
    }
    let opts = RubyOptions { singleton: singleton.map(Into::into), ..Default::default() };
    plan.enqueue(env, job, &opts).await?;
    Ok(false)
}
