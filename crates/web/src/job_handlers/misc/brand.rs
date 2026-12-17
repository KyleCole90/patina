//! BrandConfigRegenerator.process_sync.
use crate::job_handlers::Call;
use canvas_core::yaml::{self, Value as Y};
use canvas_jobs::ruby::RubyValue as R;
use canvas_jobs::worker::{Env, JobError};
use canvas_web_core::file_store::md5_hex;
use std::collections::HashMap;

#[derive(Clone)]
struct BrandRow {
    md5: String,
    variables: Option<String>,
    parent_md5: Option<String>,
    js_overrides: Option<String>,
    css_overrides: Option<String>,
    mobile_js_overrides: Option<String>,
    mobile_css_overrides: Option<String>,
}

#[derive(Clone)]
enum Thing {
    Account { id: i64, md5: String },
    Shared { id: i64, md5: String },
}

impl Thing {
    fn md5(&self) -> &str {
        match self {
            Self::Account { md5, .. } | Self::Shared { md5, .. } => md5,
        }
    }
}

fn brand_key(val: &R) -> Result<Option<String>, JobError> {
    match val {
        R::Nil => Ok(None),
        R::ActiveRecordKey { class, key } if class == "BrandConfig" => Ok(Some(key.clone())),
        R::Str(s) => Ok(Some(s.clone())),
        other => Err(JobError::new(format!("Expected BrandConfig arg, got {other:?}"))),
    }
}

fn ruby_hash_to_s(vars_yaml: Option<&str>) -> Result<String, JobError> {
    let Some(raw) = vars_yaml.filter(|s| !s.trim().is_empty()) else {
        return Ok("{}".into());
    };
    let val = yaml::decode(raw).map_err(|e| JobError::new(e.ruby_message()))?;
    let pairs = match val {
        Y::Hash(p) | Y::HashWithIndifferentAccess(p) => p,
        Y::Nil => return Ok("{}".into()),
        _ => return Err(JobError::new("Invalid brand_config variables YAML")),
    };
    let mut out = String::from("{");
    for (i, (k, v)) in pairs.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        let ks = match k {
            Y::Str(s) | Y::Symbol(s) => s.as_str(),
            _ => "",
        };
        let vs = match v {
            Y::Str(s) | Y::Symbol(s) => s.as_str(),
            _ => "",
        };
        out.push_str(&serde_json::to_string(ks).unwrap_or_else(|_| format!("\"{ks}\"")));
        out.push_str("=>");
        out.push_str(&serde_json::to_string(vs).unwrap_or_else(|_| format!("\"{vs}\"")));
    }
    out.push('}');
    Ok(out)
}

fn compute_md5(row: &BrandRow, new_parent: Option<&str>) -> Result<String, JobError> {
    let mut s = ruby_hash_to_s(row.variables.as_deref())?.replace(" => ", "=>");
    if let Some(p) = new_parent {
        s.push_str(&p.replace(" => ", "=>"));
    }
    for o in [
        &row.js_overrides,
        &row.css_overrides,
        &row.mobile_js_overrides,
        &row.mobile_css_overrides,
    ] {
        if let Some(v) = o {
            s.push_str(&v.replace(" => ", "=>"));
        }
    }
    Ok(md5_hex(s.as_bytes()))
}

fn local_parent(parent_md5: Option<&str>) -> Option<&str> {
    parent_md5.map(|p| p.rsplit_once('~').map_or(p, |(_, r)| r))
}

async fn load_brand(pool: &sqlx::PgPool, md5: &str) -> Result<Option<BrandRow>, sqlx::Error> {
    let row: Option<(
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    )> = sqlx::query_as(
        "SELECT md5, variables, parent_md5, js_overrides, css_overrides, mobile_js_overrides, mobile_css_overrides
         FROM public.brand_configs WHERE md5 = $1",
    )
    .bind(md5)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|r| BrandRow {
        md5: r.0,
        variables: r.1,
        parent_md5: r.2,
        js_overrides: r.3,
        css_overrides: r.4,
        mobile_js_overrides: r.5,
        mobile_css_overrides: r.6,
    }))
}

async fn destroy_if_unused(pool: &sqlx::PgPool, old_md5: Option<&str>) -> Result<(), sqlx::Error> {
    let Some(md5) = old_md5 else {
        return Ok(());
    };
    sqlx::query(
        "DELETE FROM public.brand_configs bc
         WHERE bc.md5 = $1
           AND NOT EXISTS (SELECT 1 FROM public.accounts a WHERE a.brand_config_md5 = bc.md5)
           AND NOT EXISTS (SELECT 1 FROM public.shared_brand_configs s WHERE s.brand_config_md5 = bc.md5)",
    )
    .bind(md5)
    .execute(pool)
    .await?;
    Ok(())
}

pub(super) async fn process_sync(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let progress_id = match call.args.first() {
        Some(R::ActiveRecord { class, id }) if class == "Progress" => *id,
        _ => return Err(JobError::new("Expected Progress argument")),
    };
    let account_id = match call.args.get(1) {
        Some(R::ActiveRecord { class, id }) if class == "Account" => *id,
        _ => return Err(JobError::new("Expected Account argument")),
    };
    let new_md5 = match call.args.get(2) {
        Some(v) => brand_key(v)?,
        None => None,
    };

    let pool = env.pool;
    let now = env.now();
    let acc: Option<(Option<String>, Option<i64>, Option<i64>)> = sqlx::query_as(
        "SELECT brand_config_md5, root_account_id, parent_account_id FROM public.accounts WHERE id = $1",
    )
    .bind(account_id)
    .fetch_optional(pool)
    .await?;
    let Some((old_md5, root_account_id, _parent_account_id)) = acc else {
        return Err(JobError::not_found("Account"));
    };

    sqlx::query(
        "UPDATE public.accounts SET brand_config_md5 = $2, updated_at = $3 WHERE id = $1",
    )
    .bind(account_id)
    .bind(new_md5.as_deref())
    .bind(now)
    .execute(pool)
    .await?;

    let mut new_configs: HashMap<String, Option<String>> = HashMap::new();
    if let Some(old) = old_md5 {
        new_configs.insert(old, new_md5.clone());
    }

    sqlx::query("UPDATE public.progresses SET completion = 1, updated_at = $2 WHERE id = $1")
        .bind(progress_id)
        .bind(now)
        .execute(pool)
        .await?;

    // Check site_admin (id == site_admin) or root account (root_account_id IS NULL or 0)
    let is_root = root_account_id.is_none() || root_account_id == Some(0);
    let site_admin_id: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM public.accounts WHERE name = 'Site Admin' AND workflow_state = 'active' ORDER BY id ASC LIMIT 1",
    )
    .fetch_optional(pool)
    .await?;
    let is_site_admin = site_admin_id == Some(account_id);

    let mut things: Vec<Thing> = Vec::new();
    let mut root_ids: Vec<i64> = Vec::new();
    if is_site_admin {
        let roots: Vec<(i64, Option<String>)> = sqlx::query_as(
            "SELECT id, brand_config_md5 FROM public.accounts
             WHERE workflow_state = 'active' AND (root_account_id IS NULL OR root_account_id = 0)
               AND id <> 0 AND id <> $1
             ORDER BY id ASC",
        )
        .bind(account_id)
        .fetch_all(pool)
        .await?;
        for (id, md5) in &roots {
            root_ids.push(*id);
            if let Some(m) = md5 {
                things.push(Thing::Account { id: *id, md5: m.clone() });
            }
        }
        if !root_ids.is_empty() {
            let shared: Vec<(i64, String)> = sqlx::query_as(
                "SELECT id, brand_config_md5 FROM public.shared_brand_configs
                 WHERE account_id = ANY($1) AND brand_config_md5 IS NOT NULL ORDER BY id ASC",
            )
            .bind(&root_ids)
            .fetch_all(pool)
            .await?;
            for (id, md5) in shared {
                things.push(Thing::Shared { id, md5 });
            }
        }
    }

    let sub_rows: Vec<(i64, Option<String>)> = if is_root {
        let mut target_roots = root_ids;
        target_roots.push(account_id);
        sqlx::query_as(
            "SELECT id, brand_config_md5 FROM public.accounts
             WHERE workflow_state = 'active' AND root_account_id = ANY($1)
             ORDER BY id ASC",
        )
        .bind(&target_roots)
        .fetch_all(pool)
        .await?
    } else {
        sqlx::query_as(
            "WITH RECURSIVE subs AS (
                SELECT id FROM public.accounts WHERE parent_account_id = $1 AND workflow_state = 'active'
                UNION ALL
                SELECT a.id FROM public.accounts a JOIN subs s ON a.parent_account_id = s.id WHERE a.workflow_state = 'active'
             )
             SELECT a.id, a.brand_config_md5 FROM public.accounts a JOIN subs s ON s.id = a.id
             ORDER BY a.id ASC",
        )
        .bind(account_id)
        .fetch_all(pool)
        .await?
    };
    let sub_ids: Vec<i64> = sub_rows.iter().map(|(id, _)| *id).collect();
    for (id, md5) in sub_rows {
        if let Some(m) = md5 {
            things.push(Thing::Account { id, md5: m });
        }
    }
    if !sub_ids.is_empty() {
        let shared: Vec<(i64, String)> = sqlx::query_as(
            "SELECT id, brand_config_md5 FROM public.shared_brand_configs
             WHERE account_id = ANY($1) AND brand_config_md5 IS NOT NULL ORDER BY id ASC",
        )
        .bind(&sub_ids)
        .fetch_all(pool)
        .await?;
        for (id, md5) in shared {
            things.push(Thing::Shared { id, md5 });
        }
    }

    let all_md5s: Vec<String> = things.iter().map(|t| t.md5().to_string()).collect();
    let mut queue: std::collections::VecDeque<Thing> = things.into_iter().collect();
    let mut spins = 0usize;
    let max_spins = queue.len() * queue.len() + 4;
    let rails_env = std::env::var("RAILS_ENV").unwrap_or_else(|_| "test".into());

    while let Some(thing) = queue.pop_front() {
        let Some(cfg) = load_brand(pool, thing.md5()).await? else {
            continue;
        };
        let parent_local = local_parent(cfg.parent_md5.as_deref());
        let is_orphan = parent_local
            .map(|p| !all_md5s.iter().any(|m| m == p))
            .unwrap_or(true);
        let ready = parent_local.is_none()
            || parent_local.is_some_and(|p| new_configs.contains_key(p))
            || is_orphan;
        if !ready && spins < max_spins {
            spins += 1;
            queue.push_back(thing);
            continue;
        }
        spins = 0;

        let target_parent: Option<String> = cfg
            .parent_md5
            .as_deref()
            .and_then(|_| parent_local.and_then(|p| new_configs.get(p).cloned()).flatten())
            .or_else(|| new_md5.clone());
        let cloned_md5 = compute_md5(&cfg, target_parent.as_deref())?;
        sqlx::query(
            "INSERT INTO public.brand_configs
             (md5, variables, share, name, created_at, js_overrides, css_overrides, mobile_js_overrides, mobile_css_overrides, parent_md5)
             VALUES ($1, $2, FALSE, NULL, $3, $4, $5, $6, $7, $8)
             ON CONFLICT (md5) DO NOTHING",
        )
        .bind(&cloned_md5)
        .bind(cfg.variables.as_deref())
        .bind(now)
        .bind(cfg.js_overrides.as_deref())
        .bind(cfg.css_overrides.as_deref())
        .bind(cfg.mobile_js_overrides.as_deref())
        .bind(cfg.mobile_css_overrides.as_deref())
        .bind(target_parent.as_deref())
        .execute(pool)
        .await?;

        let mut conn = pool.acquire().await?;
        let _ = canvas_migrate::brand::save_files(&mut conn, &rails_env, &cloned_md5).await;
        drop(conn);

        match &thing {
            Thing::Account { id, md5: old } => {
                sqlx::query(
                    "UPDATE public.accounts SET brand_config_md5 = $2, updated_at = $3 WHERE id = $1",
                )
                .bind(id)
                .bind(&cloned_md5)
                .bind(now)
                .execute(pool)
                .await?;
                destroy_if_unused(pool, Some(old.as_str())).await?;
            }
            Thing::Shared { id, md5: old } => {
                sqlx::query(
                    "UPDATE public.shared_brand_configs SET brand_config_md5 = $2, updated_at = $3 WHERE id = $1",
                )
                .bind(id)
                .bind(&cloned_md5)
                .bind(now)
                .execute(pool)
                .await?;
                destroy_if_unused(pool, Some(old.as_str())).await?;
            }
        }
        new_configs.insert(cfg.md5, Some(cloned_md5));
    }

    Ok(())
}
