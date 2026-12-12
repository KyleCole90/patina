//! `Lti::AssetProcessorTiiMigrationsApiController`: `index`, `create` and
//! `migrate_all` behind `gates::account_checks` (`Family::TiiMigrations`).

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_core::yaml::{self, RubyValue};
use canvas_db::lti_tii_rows::{self as rows, COORDINATOR_TAG, PROGRESS_TAG, TiiProgress};
use canvas_jobs::progress::{self, Event, Progress};
use canvas_jobs::queue::{Strand, priority};
use canvas_jobs::ruby::{RubyOptions, Target, progress_job_options, progress_process_job, shard_id_from_default};
use serde_json::{Map, Value, json};

use super::Env;
use super::gates::{self, Family};
use crate::AppState;
use crate::api::{self, Fallback, Param};

type Outcome = Result<Response, Fallback>;

fn account_param(p: &[(String, String)]) -> String {
    p.iter().find(|(k, _)| k == "account_id").map(|(_, v)| v.clone()).unwrap_or_default()
}

macro_rules! handler {
    ($name:ident, $root:expr, $action:ident) => {
        pub async fn $name(State(app): State<AppState>, Path(p): Path<Vec<(String, String)>>, req: Request) -> Response {
            let raw = account_param(&p);
            let json = gates::api_json(&req);
            api::serve_json(app, req, move |call| async move {
                let (e, acc) = gates::pass!(gates::account_checks(&call, json, &raw, Family::TiiMigrations { root: $root }).await?);
                $action(&e, acc.id).await
            })
            .await
        }
    };
}

handler!(index, true, index_action);
handler!(create, false, create_action);
handler!(migrate_all, true, migrate_all_action);

/// `results&.dig(key)` on a progress's serialized results.
fn results_dig(raw: Option<&str>, key: &str) -> Result<Value, Fallback> {
    let Some(text) = raw else { return Ok(Value::Null) };
    let v = crate::api::raised::yaml(text)?;
    let found = match &v {
        yaml::Value::Nil => None,
        yaml::Value::Hash(h) => h.iter().find_map(|(k, v)| matches!(k, yaml::Value::Symbol(s) if s == key).then_some(v)),
        yaml::Value::HashWithIndifferentAccess(h) => h.iter().find_map(|(k, v)| matches!(k, yaml::Value::Str(s) if s == key).then_some(v)),
        // `dig` on anything else: `Array#dig` casts the key, the rest have no `dig`
        yaml::Value::Array(_) => {
            return Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into()));
        }
        other => {
            let on = match other {
                yaml::Value::Bool(true) => "true",
                yaml::Value::Bool(false) => "false",
                yaml::Value::Str(_) => "an instance of String",
                yaml::Value::Int(_) => "an instance of Integer",
                yaml::Value::Float(_) => "an instance of Float",
                yaml::Value::Symbol(_) => "an instance of Symbol",
                _ => return Err(Fallback("tii migration progress results of another class")),
            };
            return Err(Fallback::raised("NoMethodError", format!("undefined method 'dig' for {on}")));
        }
    };
    found.map_or(Ok(Value::Null), crate::api::raised::yaml_json)
}

/// `fetch_accounts_with_tii_tools` for `root`.
async fn accounts_with_tii_tools(e: &Env<'_>, root: i64) -> Result<Vec<(i64, String, Option<Value>)>, Fallback> {
    let ids = rows::account_ids_with_tii_proxies(e.pool, root).await?;
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    // `batch_find_migration_progress`: `index_by(&:context_id)` keeps the last
    let mut latest: Vec<(i64, TiiProgress)> = Vec::new();
    for p in rows::account_progresses(e.pool, &ids, PROGRESS_TAG).await? {
        latest.retain(|(id, _)| *id != p.context_id);
        latest.push((p.context_id, p));
    }
    let mut out = Vec::new();
    for (id, name) in rows::accounts_by_id(e.pool, &ids).await? {
        let progress = match latest.iter().find(|(c, _)| *c == id) {
            Some((_, p)) => Some(json!({
                "id": p.id,
                "workflow_state": p.workflow_state,
                "completion": p.completion,
                "message": p.message,
                "results": { "migration_report_url": results_dig(p.results.as_deref(), "migration_report_url")? },
            })),
            None => None,
        };
        out.push((id, name, progress));
    }
    Ok(out)
}

async fn index_action(e: &Env<'_>, root: i64) -> Outcome {
    let accounts: Vec<Value> = accounts_with_tii_tools(e, root)
        .await?
        .into_iter()
        .map(|(id, name, progress)| {
            let mut h = Map::new();
            h.insert("account_name".into(), json!(name));
            h.insert("account_id".into(), json!(id));
            if let Some(p) = progress {
                h.insert("migration_progress".into(), p);
            }
            Value::Object(h)
        })
        .collect();
    let coordinator = match rows::latest_progress(e.pool, root, COORDINATOR_TAG, false).await? {
        Some(c) => json!({
            "id": c.id,
            "workflow_state": c.workflow_state,
            "consolidated_report_url": results_dig(c.results.as_deref(), "consolidated_report_url")?,
        }),
        None => Value::Null,
    };
    Ok(e.call.json(json!({ "accounts": accounts, "coordinator_progress": coordinator })))
}

/// `params[:email]` as the worker stores it.
fn email(e: &Env<'_>) -> Result<RubyValue, Fallback> {
    fn scalar(p: &Param) -> Option<RubyValue> {
        match p {
            Param::Null => Some(RubyValue::Nil),
            Param::Str(s) => Some(RubyValue::Str(s.clone())),
            Param::Bool(b) => Some(RubyValue::Bool(*b)),
            Param::Num(n) => n.parse().ok().map(RubyValue::Int),
            _ => None,
        }
    }
    match e.call.params.value("email") {
        None => Some(RubyValue::Nil),
        Some(Param::List(items)) => items.iter().map(scalar).collect::<Option<Vec<_>>>().map(RubyValue::Array),
        Some(p) => scalar(p),
    }
    .ok_or(Fallback("tii migration email that is a hash or a float"))
}

/// The new progress of `create_migration_progress`, before its job: an
/// existing pending one is returned as is.
async fn new_progress(
    conn: &mut canvas_db::PgConnection,
    e: &Env<'_>,
    account: i64,
    coordinator: Option<i64>,
    now: chrono::NaiveDateTime,
) -> Result<Progress, Fallback> {
    let mut p = progress::create(conn, PROGRESS_TAG, "Account", account, e.user_id(), now).await?;
    if let Some(c) = coordinator {
        let results = yaml::encode_ruby(&RubyValue::Hash(vec![(RubyValue::Symbol("coordinator_id".into()), RubyValue::Int(c))]));
        progress::set_results(conn, p.id, &results, now).await?;
        p.results = Some(results);
    }
    Ok(p)
}

/// `progress.process_job(Lti::AssetProcessorTiiMigrationWorker.new(account, email, coordinator_id), :perform, ...)`.
async fn enqueue(
    conn: &mut canvas_db::PgConnection,
    e: &Env<'_>,
    p: &Progress,
    email: &RubyValue,
    coordinator: Option<i64>,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    let coordinator_id = coordinator.map_or(RubyValue::Nil, RubyValue::Int);
    let sym = |s: &str| RubyValue::Symbol(s.into());
    let ivar = |s: &str| RubyValue::Str(s.into());
    let target = Target::Object {
        class: "Lti::AssetProcessorTiiMigrationWorker".into(),
        ivars: vec![
            (ivar("account"), RubyValue::ActiveRecord { class: "Account".into(), id: p.context_id }),
            (ivar("email"), email.clone()),
            (ivar("coordinator_id"), coordinator_id.clone()),
            (ivar("results"), RubyValue::Hash(vec![(sym("proxies"), RubyValue::Hash(vec![])), (sym("coordinator_id"), coordinator_id)])),
            (ivar("migrated_tool_proxies"), RubyValue::Array(vec![])),
        ],
    };
    let shard = shard_id_from_default(e.shard);
    let global = e.shard * canvas_core::id::IDS_PER_SHARD + p.context_id;
    let opts = RubyOptions {
        priority: priority::HIGH,
        strand: Strand::One(format!("tii_migration_account_{global}")),
        ..progress_job_options(shard)
    };
    progress_process_job(conn, p, target, "perform", vec![], vec![], opts, false, now)
        .await
        .map_err(Fallback::after_write)?;
    Ok(())
}

async fn create_action(e: &Env<'_>, account: i64) -> Outcome {
    let email = email(e)?;
    let now = e.call.ctx.clock.now_naive();
    let mut conn = e.pool.acquire().await?;
    let p = match rows::latest_progress(e.pool, account, PROGRESS_TAG, true).await? {
        Some(existing) => progress::find(&mut conn, existing.id).await?.ok_or(Fallback::NOT_FOUND)?,
        None => {
            let p = new_progress(&mut conn, e, account, None, now).await?;
            enqueue(&mut conn, e, &p, &email, None, now).await?;
            p
        }
    };
    // `pending?`: no results
    Ok(e.call.json(p.json(None, &e.call.origin)))
}

async fn migrate_all_action(e: &Env<'_>, root: i64) -> Outcome {
    let email = email(e)?;
    let eligible: Vec<i64> =
        accounts_with_tii_tools(e, root).await?.into_iter().filter(|(_, _, p)| p.is_none()).map(|(id, ..)| id).collect();
    let bulk_migration_id = crate::routes::assignments::random_uuid_v4()?;
    let now = e.call.ctx.clock.now_naive();
    let mut conn = e.pool.acquire().await?;
    let coordinator = progress::create(&mut conn, COORDINATOR_TAG, "Account", root, e.user_id(), now).await?;
    let results = yaml::encode_ruby(&RubyValue::Hash(vec![
        (RubyValue::Symbol("bulk_migration_id".into()), RubyValue::Str(bulk_migration_id.clone())),
        (RubyValue::Symbol("email".into()), email.clone()),
    ]));
    progress::set_results(&mut conn, coordinator.id, &results, now).await.map_err(Fallback::after_write)?;
    progress::fire(&mut conn, coordinator.id, Event::Start, now).await.map_err(Fallback::after_write)?;
    // `Account.transaction`; each job is enqueued after the commit
    let mut tx = e.pool.begin().await.map_err(Fallback::after_write)?;
    let mut created = Vec::with_capacity(eligible.len());
    for &account in &eligible {
        created.push(new_progress(&mut tx, e, account, Some(coordinator.id), now).await.map_err(Fallback::after_write)?);
    }
    tx.commit().await.map_err(Fallback::after_write)?;
    for p in &created {
        enqueue(&mut conn, e, p, &email, Some(coordinator.id), now).await?;
    }
    Ok(e.call.json(json!({
        "progress_ids": created.iter().map(|p| p.id).collect::<Vec<_>>(),
        "account_ids": eligible,
        "bulk_migration_id": bulk_migration_id,
        "coordinator_id": coordinator.id,
    })))
}
