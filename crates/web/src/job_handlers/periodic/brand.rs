//! Reconcile stale local brand ancestors before updating account references.
use super::{Call, Env, JobError};
use canvas_core::yaml::{self, Value as Y};
use canvas_db::brand_configs_rows as db;
use canvas_jobs::{
    queue::priority,
    ruby::{self, PerformableMethod, RubyJob, RubyOptions, RubyValue as R},
};
use canvas_web_core::api::{params::Param, raised};
use serde_json::Value;

pub(super) async fn run(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    if call.method == "process_account_async" {
        let [R::ActiveRecord { class, id }] = call.args.as_slice() else {
            return Err(JobError::new("Expected root account"));
        };
        if class != "Account" {
            return Err(JobError::new("Expected Account"));
        }
        return reconcile(env, call, *id).await;
    }
    let Some(shard) = call.shard_id else { return Ok(()) };
    if shard == canvas_db::default_shard_id(&env.login_pool()).await? {
        return Ok(());
    }
    let roots: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM accounts WHERE root_account_id=0 AND id<>0 AND workflow_state<>'deleted' ORDER BY id",
    )
    .fetch_all(env.pool)
    .await?;
    for id in roots {
        if env.local {
            reconcile(env, call, id).await?;
            continue;
        }
        let job = RubyJob::PerformableMethod(
            PerformableMethod::on_class("BrandConfigReconciler", "process_account_async").arg(R::ActiveRecord {
                class: "Account".into(),
                id,
            }),
        );
        let opts = RubyOptions {
            priority: priority::LOWER,
            shard_id: Some(shard),
            singleton: Some(format!(
                "BrandConfigReconciler:{}",
                shard * canvas_core::id::IDS_PER_SHARD + id
            )),
            max_attempts: 1,
            ..Default::default()
        };
        ruby::enqueue(&mut *env.pool.acquire().await?, &job, &opts, env.now())
            .await
            .map_err(|e| JobError::new(format!("{e:?}")))?;
    }
    Ok(())
}

async fn reconcile(env: &Env<'_>, call: &Call, root: i64) -> Result<(), JobError> {
    let mut failed = std::collections::HashSet::new();
    for _ in 0..5 {
        let rows:Vec<(bool,i64,i64,String)>=sqlx::query_as("WITH RECURSIVE tree AS (
 SELECT id,brand_config_md5,workflow_state,0 AS depth FROM accounts WHERE id=$1
 UNION ALL SELECT a.id,a.brand_config_md5,a.workflow_state,t.depth+1 FROM accounts a JOIN tree t ON a.parent_account_id=t.id WHERE a.root_account_id=$1 AND t.depth<50
 ), refs AS (SELECT false AS shared,id,id AS account,brand_config_md5,depth FROM tree WHERE depth>0 AND workflow_state<>'deleted'
 UNION ALL SELECT true,s.id,s.account_id,s.brand_config_md5,t.depth FROM shared_brand_configs s JOIN tree t ON s.account_id=t.id WHERE t.depth>0)
 SELECT shared,id,account,md5 FROM refs JOIN brand_configs b ON b.md5=refs.brand_config_md5 WHERE b.parent_md5 IS NOT NULL ORDER BY shared,depth,id")
 .bind(root).fetch_all(env.pool).await?;
        let mut changed = false;
        for (shared, id, account, old) in rows {
            if failed.contains(&(shared, id)) {
                continue;
            }
            match repair(env, call, account, (shared, id), &old).await {
                Ok(updated) => changed |= updated,
                Err(e) => {
                    failed.insert((shared, id));
                    // handle_error: Canvas::Errors.capture_exception(:brand_config_reconciler, e).
                    // ErrorReport lives on the default shard.
                    let login = env.login_pool();
                    let home = Env { pool: &login, flags: env.flags, local: env.local, now: env.now };
                    let tag = vec![(Y::Str("type".into()), Y::Str("brand_config_reconciler".into()))];
                    crate::job_handlers::grading::capture::capture(&home, "brand_config_reconciler", &e.message, tag)
                        .await?;
                    tracing::error!(root,shared,id,error=%e.message,"failed to reconcile brand");
                }
            }
        }
        if !changed {
            break;
        }
    }
    Ok(())
}

/// `account.first_parent_brand_config` with its shard: the first ancestor
/// on this shard with a theme, else Site Admin's (on the default shard).
async fn first_parent(env: &Env<'_>, account: i64, current: i64) -> Result<(Option<String>, Option<(Value, i64)>), JobError> {
    let json = |s: String| serde_json::from_str::<Value>(&s).map_err(|e| JobError::new(e.to_string()));
    let local: Option<String> = sqlx::query_scalar(
        "WITH RECURSIVE chain AS (
           SELECT id, parent_account_id, brand_config_md5, 0 AS depth FROM accounts WHERE id = $1
           UNION ALL SELECT a.id, a.parent_account_id, a.brand_config_md5, c.depth + 1 FROM accounts a
           JOIN chain c ON a.id = c.parent_account_id WHERE c.depth < 50)
         SELECT brand_config_md5 FROM chain WHERE depth > 0 AND brand_config_md5 IS NOT NULL ORDER BY depth LIMIT 1",
    )
    .bind(account)
    .fetch_optional(env.pool)
    .await?;
    if let Some(md5) = &local {
        let config = db::config_json(env.pool, md5).await?.map(json).transpose()?;
        return Ok((local, config.map(|c| (c, current))));
    }
    let login = env.login_pool();
    let Some(admin) = canvas_db::accounts::special(&login, "site_admin").await? else {
        return Ok((None, None));
    };
    let md5: Option<String> = sqlx::query_scalar("SELECT brand_config_md5 FROM accounts WHERE id=$1")
        .bind(admin.id)
        .fetch_one(&login)
        .await?;
    let Some(md5) = md5 else { return Ok((None, None)) };
    let config = db::config_json(&login, &md5).await?.map(json).transpose()?;
    let default = canvas_db::default_shard_id(&login).await?;
    Ok((None, config.map(|c| (c, default))))
}

/// `BrandConfig#parent`: the parent on its own shard (`shard~md5`).
async fn parent_exists(env: &Env<'_>, parent_md5: &str, current: i64) -> Result<bool, JobError> {
    let (shard, md5) = match parent_md5.split_once('~') {
        Some((shard, md5)) => (shard.parse::<i64>().map_err(|_| JobError::new("Invalid parent shard"))?, md5),
        None => (current, parent_md5),
    };
    let login = env.login_pool();
    let pool = if shard == current {
        env.pool.clone()
    } else {
        match canvas_db::shards::shard_pool(&login, shard).await? {
            Some(pool) => pool,
            None if shard == canvas_db::default_shard_id(&login).await? => login,
            // Shard.lookup found nothing.
            None => return Ok(false),
        }
    };
    Ok(db::config_json(&pool, md5).await?.is_some())
}

async fn repair(
    env: &Env<'_>,
    call: &Call,
    account: i64,
    (shared, id): (bool, i64),
    old: &str,
) -> Result<bool, JobError> {
    let json = |s: String| serde_json::from_str::<Value>(&s).map_err(|e| JobError::new(e.to_string()));
    let Some(config) = db::config_json(env.pool, old).await?.map(json).transpose()? else {
        return Ok(false);
    };
    let Some(previous) = config["parent_md5"].as_str() else {
        return Ok(false);
    };
    let current = env.current_shard_id().await?;
    let local_parent = previous.rsplit('~').next().unwrap_or(previous);
    let (batch, parent) = first_parent(env, account, current).await?;
    let parent_md5 = parent.as_ref().and_then(|(v, _)| v["md5"].as_str());
    // detect_account_issues / detect_stale_shared_brand_configs
    let orphaned = !shared
        && db::config_json(env.pool, local_parent).await?.is_none()
        && !parent_exists(env, previous, current).await?;
    let stale = Some(local_parent) != batch.as_deref() && Some(local_parent) != parent_md5;
    if !orphaned && !stale {
        return Ok(false);
    }
    // BrandConfig#clone_with_new_parent
    let md5 = parent.as_ref().and_then(|(v, shard)| {
        let md5 = v["md5"].as_str()?;
        Some(if *shard == current { md5.to_owned() } else { format!("{shard}~{md5}") })
    });
    let md5 = md5.as_deref();
    let mut vars = raised::yaml(config["variables"].as_str().unwrap_or("--- {}")).map_err(|e| JobError::new(e.0))?;
    if let Y::Hash(entries) = vars {
        vars = Y::HashWithIndifferentAccess(entries)
    }
    let variables = Param::from_json(raised::yaml_as_json(&vars).map_err(|e| JobError::new(e.0))?);
    let overrides = [
        "js_overrides",
        "css_overrides",
        "mobile_js_overrides",
        "mobile_css_overrides",
    ]
    .map(|k| config[k].as_str().map(str::to_string));
    let mut digest = variables.ruby_to_s().replace(" => ", "=>");
    digest.push_str(md5.unwrap_or_default());
    for v in overrides.iter().flatten() {
        digest.push_str(&v.replace(" => ", "=>"))
    }
    let key = canvas_web_core::file_store::md5_hex(digest.as_bytes());
    if db::config_json(env.pool, &key).await?.is_none() {
        let raw = (!variables.blank()).then(|| yaml::encode(&vars));
        db::insert_config(
            &mut *env.pool.acquire().await?,
            &key,
            raw.as_deref(),
            md5,
            &overrides,
            env.now(),
        )
        .await?;
    }
    Call {
        tag: "BrandConfig#save_and_sync_to_s3!".into(),
        receiver: R::ActiveRecordKey {
            class: "BrandConfig".into(),
            key: key.clone(),
        },
        method: "save_and_sync_to_s3!".into(),
        args: vec![],
        payload: R::Nil,
        shard_id: call.shard_id,
        job_id: call.job_id,
    }
    .perform(env)
    .await?;
    let sql = if shared {
        "UPDATE shared_brand_configs SET brand_config_md5=$1,updated_at=$2 WHERE id=$3 AND brand_config_md5=$4"
    } else {
        "UPDATE accounts SET brand_config_md5=$1,updated_at=$2 WHERE id=$3 AND brand_config_md5=$4"
    };
    let updated = sqlx::query(sql)
        .bind(key)
        .bind(env.now())
        .bind(id)
        .bind(old)
        .execute(env.pool)
        .await?
        .rows_affected();
    if updated > 0 {
        db::destroy_if_unused(env.pool, old).await?
    }
    Ok(updated > 0)
}
