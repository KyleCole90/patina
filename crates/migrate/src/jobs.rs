use crate::{Result, fixups};
use canvas_jobs::{
    progress,
    queue::{OnConflict, Strand},
    registry::{Call, WebHandlers},
    ruby::{self, PerformableMethod as Method, RubyJob, RubyOptions, RubyValue as R},
    worker::{Env, JobError},
};
use sqlx::{PgConnection, PgPool, postgres::PgPoolOptions, query_scalar};
use std::sync::OnceLock;
use tokio::sync::Mutex;

static JOBS_POOL: OnceLock<Mutex<Option<(String, PgPool)>>> = OnceLock::new();

async fn remote_jobs_pool(db: &mut PgConnection) -> Result<Option<PgPool>> {
    let url: Option<String> =
        query_scalar("SELECT nullif(current_setting('canvas.migrate_jobs_url', true), '')")
            .fetch_one(&mut *db)
            .await?;
    let Some(url) = url else {
        return Ok(None);
    };
    let lock = JOBS_POOL.get_or_init(|| Mutex::new(None));
    let mut guard = lock.lock().await;
    if let Some((cached, pool)) = guard.as_ref()
        && cached == &url
    {
        return Ok(Some(pool.clone()));
    }
    let pool = PgPoolOptions::new().max_connections(2).connect(&url).await?;
    *guard = Some((url, pool.clone()));
    Ok(Some(pool))
}

macro_rules! operations {
    ($($version:literal => $class:literal),*) => {
        const OPERATIONS: &[(&str,&str)] = &[$(($version,concat!("DataFixup::",$class))),*];
        const TAGS: &[&str] = &[$(concat!("DataFixup::",$class,"#run"),)*
            $(concat!("DataFixup::",$class,"#process_range"),)*
            "DataFixup::AddAttachmentAssociationsToAllAssets.filter_data_and_process",
            "Attachment#infer_encoding",
            "Folder#clear_downstream_permissions",
            "DeveloperKey#manage_external_tools_on_shard",
            "ContextExternalTool#update_unified_tool_id",
            "Lti::ToolConfiguration#update_unified_tool_id",
            "BrandConfig#clear_dependent_caches",
            "BrandConfig#save_and_sync_to_s3!",
            "DataFixup::ClearEmptyArrayPublicJwkOnDeveloperKeys#delete_audit_attachment",
            "DataFixup::CleanLtiToolConfigurations#delete_audit_attachment",
            "DataFixup::Lti::SetRegistrationInactiveForOffBindings#delete_audit_attachment",
            "DataFixup::Lti::BackfillForcedOnRegistrations#delete_audit_attachment",
            "DataFixup::Lti::BackfillInheritedRegistrations#delete_audit_attachment",
            "DataFixup::AddRoleOverridesForNewPermission.run",
            "DataFixup::BackfillManageRulesPermissions.run",
            "DataFixup::RemoveCovidHelpLink.run",
            "DataFixup::CreateMissingSubAssignmentSubmissions.run",
            "DataFixup::AddAttachmentAssociationsToAllAssets.run",
            "DataFixup::AddAttachmentAssociationsToAssets.process_model_and_create_attachment_association",
        ];
    }
}
operations! {
    "20260203134857" => "RevertExternalToolsShowScopes",
    "20260210234646" => "ClearEmptyArrayPublicJwkOnDeveloperKeys",
    "20260210235011" => "CleanLtiToolConfigurations",
    "20260213115455" => "ApplyOverlaysToManualRegistrations",
    "20260218150746" => "MoveAttachmentAssociationsToReplacedAttachments",
    "20260227111852" => "FixLtiContextControlPaths",
    "20260310150000" => "RemoveSyllabusExternalLinkEnhancements",
    "20260311102627" => "PopulateSamlMetadata",
    "20260323000002" => "Lti::BackfillInheritedRegistrations",
    "20260325201852" => "Lti::BackfillForcedOnRegistrations",
    "20260327120000" => "Lti::SetRegistrationInactiveForOffBindings",
    "20260401000210" => "AddAttachmentAssociationsToConversationMessages",
    "20260422164602" => "RecalculateAdminEnrollmentStatesForCourseDatesRegression"
}

pub const HANDLERS: WebHandlers = WebHandlers {
    tags: TAGS,
    perform: |env, call| Box::pin(perform(env, call)),
    on_permanent_failure: |_, _, _| Box::pin(async { Ok(()) }),
};

async fn perform(env: &Env<'_>, call: &Call) -> std::result::Result<(), JobError> {
    let mut tx = env.pool.begin().await?;
    if let Some(sid) = call.shard_id {
        sqlx::query("SELECT set_config('canvas.migrate_shard_id', $1, true)")
            .bind(sid.to_string())
            .execute(&mut *tx)
            .await?;
    }
    let mut bounds = (i64::MIN, i64::MAX);
    let version = match call.tag.as_str() {
        "DeveloperKey#manage_external_tools_on_shard"
        | "ContextExternalTool#update_unified_tool_id"
        | "Folder#clear_downstream_permissions"
        | "Attachment#infer_encoding"
        | "Lti::ToolConfiguration#update_unified_tool_id" => {
            let R::ActiveRecord { id, .. } = &call.receiver else {
                return Err(JobError::new("Expected record"));
            };
            if call.method == "manage_external_tools_on_shard" {
                crate::deployments::manage(&mut tx, *id, &call.args).await
            } else if call.tag.starts_with("ContextExternalTool#") {
                crate::deployments::unified_id(&mut tx, *id).await
            } else if call.method == "clear_downstream_permissions" {
                crate::audit::permissions(&mut tx, *id).await
            } else if call.method == "infer_encoding" {
                crate::audit::infer_encoding(&mut tx, *id, env.local).await
            } else {
                crate::lti::unified_id(&mut tx, *id).await
            }
            .map_err(|e| JobError::new(e.to_string()))?;
            return Ok(tx.commit().await?);
        }
        "BrandConfig#clear_dependent_caches" | "BrandConfig#save_and_sync_to_s3!" => {
            let R::ActiveRecordKey { key, .. } = &call.receiver else {
                return Err(JobError::new("Missing brand digest"));
            };
            if call.method == "save_and_sync_to_s3!" {
                let environment = if env.local { "test" } else { "production" };
                crate::brand::save_files(&mut tx, environment, key).await
            } else {
                brand_caches(&mut tx, key).await
            }
                .map_err(|e| JobError::new(e.to_string()))?;
            return Ok(tx.commit().await?);
        }
        _ if call.method == "delete_audit_attachment" => {
            let [R::ActiveRecord { class, id }] = call.args.as_slice() else {
                return Err(JobError::new("Expected audit attachment"));
            };
            if class != "Attachment" {
                return Err(JobError::new("Expected audit attachment"));
            }
            crate::audit::expire(&mut tx, *id)
                .await
                .map_err(|e| JobError::new(e.to_string()))?;
            return Ok(tx.commit().await?);
        }
        "DataFixup::AddRoleOverridesForNewPermission.run" => {
            let [R::Symbol(old), R::Symbol(new)] = call.args.as_slice() else {
                return Err(JobError::new("Expected two permissions"));
            };
            sqlx::query(include_str!("../sql/permissions.sql"))
                .bind(old)
                .bind(new)
                .execute(&mut *tx)
                .await?;
            return Ok(tx.commit().await?);
        }
        "DataFixup::BackfillManageRulesPermissions.run" => "20260331183954",
        "DataFixup::RemoveCovidHelpLink.run" => "20260219210047",
        "DataFixup::CreateMissingSubAssignmentSubmissions.run" => "20260224132152",
        "DataFixup::AddAttachmentAssociationsToAllAssets.run" => {
            crate::ranges::assets(&mut tx)
                .await
                .map_err(|e| JobError::new(e.to_string()))?;
            return Ok(tx.commit().await?);
        }
        "DataFixup::AddAttachmentAssociationsToAllAssets.filter_data_and_process" => {
            crate::ranges::filter(&mut tx, &call.args)
                .await
                .map_err(|e| JobError::new(e.to_string()))?;
            return Ok(tx.commit().await?);
        }
        "DataFixup::AddAttachmentAssociationsToAssets.process_model_and_create_attachment_association" =>
        {
            let [R::Class(model), R::Symbol(field), R::Array(ids)] = call.args.as_slice() else {
                return Err(JobError::new("Expected course IDs"));
            };
            if model != "Course" || field != "syllabus_body" {
                return Err(JobError::new("Unexpected course field"));
            }
            let ids = ids
                .iter()
                .map(|v| match v {
                    R::Int(id) => Ok(*id),
                    _ => Err(JobError::new("Invalid course ID")),
                })
                .collect::<std::result::Result<Vec<_>, _>>()?;
            crate::content::associate(&mut tx, true, false, Some(&ids), None)
                .await
                .map_err(|e| JobError::new(e.to_string()))?;
            return Ok(tx.commit().await?);
        }
        tag => {
            let (class, method) = tag
                .rsplit_once('#')
                .ok_or_else(|| JobError::new("Invalid operation"))?;
            let version = OPERATIONS
                .iter()
                .find(|(_, c)| *c == class)
                .ok_or_else(|| JobError::new("Unknown data fix"))?
                .0;
            if method == "run" {
                crate::ranges::schedule(&mut tx, version, call)
                    .await
                    .map_err(|e| JobError::new(e.to_string()))?;
                // The worker owns Progress::Work transitions. BaseOperation
                // additionally persists the operation's (empty) results hash.
                if let Some(R::ActiveRecord { class, id }) = call.field("progress")
                    && class == "Progress"
                {
                    progress::set_results(&mut tx, *id, "--- {}\n", env.now()).await?;
                }
                return Ok(tx.commit().await?);
            }
            let [R::Int(lo), R::Int(hi)] = call.args.as_slice() else {
                return Err(JobError::new("Invalid range"));
            };
            bounds = (*lo, *hi);
            version
        }
    };
    fixups::run(&mut tx, version, false, false, bounds, Some(&call.receiver))
        .await
        .map_err(|e| JobError::new(e.to_string()))?;
    Ok(tx.commit().await?)
}

pub async fn shard(db: &mut PgConnection) -> Result<i64> {
    if let Some(id) = query_scalar::<_, Option<i64>>(
        "SELECT nullif(current_setting('canvas.migrate_shard_id', true), '')::bigint",
    )
    .fetch_one(&mut *db)
    .await?
    {
        return Ok(id);
    }
    Ok(query_scalar("SELECT id FROM public.switchman_shards WHERE (current_schema()='public' AND \"default\") OR name=current_schema() ORDER BY id LIMIT 1").fetch_one(db).await?)
}

pub async fn server_id(db: &mut PgConnection) -> Result<String> {
    if let Some(id) = query_scalar::<_, Option<String>>(
        "SELECT nullif(current_setting('canvas.migrate_server_id', true), '')",
    )
    .fetch_one(&mut *db)
    .await?
    {
        return Ok(id);
    }
    Ok(std::env::var("CANVAS_DATABASE_SERVER_ID").unwrap_or_else(|_| "production".into()))
}

pub fn record(class: &str, id: i64) -> R {
    R::ActiveRecord {
        class: class.into(),
        id,
    }
}

pub async fn enqueue_job(
    db: &mut PgConnection,
    job: &RubyJob,
    opts: &RubyOptions,
    now: chrono::NaiveDateTime,
) -> Result<()> {
    if let Some(pool) = remote_jobs_pool(db).await? {
        let mut conn = pool.acquire().await?;
        ruby::enqueue(&mut *conn, job, opts, now)
            .await
            .map_err(|e| format!("{e:?}"))?;
    } else {
        ruby::enqueue(db, job, opts, now)
            .await
            .map_err(|e| format!("{e:?}"))?;
    }
    Ok(())
}

pub async fn send(db: &mut PgConnection, method: Method, mut opts: RubyOptions) -> Result<()> {
    opts.shard_id = Some(shard(db).await?);
    enqueue_job(
        db,
        &RubyJob::PerformableMethod(method),
        &opts,
        chrono::Utc::now().naive_utc(),
    )
    .await
}

pub fn operation_name(class: &str) -> String {
    let mut name = String::new();
    for c in class.rsplit("::").next().unwrap().chars() {
        if c.is_uppercase() && !name.is_empty() {
            name.push('_');
        }
        name.push(c.to_ascii_lowercase());
    }
    name
}

pub fn operation(
    class: &str,
    shard: i64,
    account: Option<i64>,
    time: i64,
    progress: Option<i64>,
    method: &str,
) -> Method {
    let mut vars = vec![
        (
            R::Str("switchman_shard".into()),
            record("Switchman::Shard", shard),
        ),
        (R::Str("time".into()), R::Int(time)),
        (R::Str("results".into()), R::Hash(vec![])),
        (
            R::Str("context".into()),
            account.map_or(R::Nil, |id| record("Account", id)),
        ),
    ];
    if let Some(id) = progress {
        vars.push((R::Str("progress".into()), record("Progress", id)));
    }
    Method::on_object(class, vars, method)
}

pub async fn context(db: &mut PgConnection) -> Result<Option<i64>> {
    Ok(query_scalar("SELECT coalesce((SELECT id FROM accounts WHERE root_account_id=0 AND workflow_state='active' AND external_status IN ('administrative','free_for_teachers') ORDER BY id LIMIT 1),(SELECT value::bigint FROM settings WHERE name='default_account_id'))").fetch_one(db).await?)
}

pub async fn schedule(db: &mut PgConnection, version: &str) -> Result<bool> {
    if let Some(&(_, class)) = OPERATIONS.iter().find(|(v, _)| *v == version) {
        let shard = shard(db).await?;
        let account = context(db).await?;
        let now = chrono::Utc::now().naive_utc();
        let name = operation_name(class);
        let opts = RubyOptions {
            shard_id: Some(shard),
            singleton: Some(format!("operations/{name}/shards/{shard}")),
            on_conflict: Some(OnConflict::Overwrite),
            ..Default::default()
        };
        let time = now.and_utc().timestamp();
        if version == "20260218150746"
            && let Some(account) = account
        {
            let tag = format!("shards/{shard}/time/{time}/data_fixup/{name}");
            let p = progress::create(db, &tag, "Account", account, None, now).await?;
            let pm = operation(class, shard, Some(account), time, Some(p.id), "run");
            let job_opts = RubyOptions {
                priority: 20,
                ..opts
            };
            if let Some(pool) = remote_jobs_pool(db).await? {
                let mut conn = pool.acquire().await?;
                ruby::progress_process_job(
                    &mut *conn,
                    &p,
                    pm.object,
                    "run",
                    vec![],
                    vec![],
                    job_opts,
                    false,
                    now,
                )
                .await
                .map_err(|e| format!("{e:?}"))?;
            } else {
                ruby::progress_process_job(
                    db,
                    &p,
                    pm.object,
                    "run",
                    vec![],
                    vec![],
                    job_opts,
                    false,
                    now,
                )
                .await
                .map_err(|e| format!("{e:?}"))?;
            }
        } else {
            send(
                db,
                operation(class, shard, account, time, None, "run")
                    .permanent_fail_cb("fail_with_error!"),
                opts,
            )
            .await?;
        }
        return Ok(true);
    }
    let mut opts = RubyOptions {
        priority: 20,
        ..Default::default()
    };
    let (old, permissions) = fixups::permissions(version);
    let module = match version {
        "20260331183954" => "DataFixup::BackfillManageRulesPermissions",
        "20260219210047" => "DataFixup::RemoveCovidHelpLink",
        "20260224132152" => "DataFixup::CreateMissingSubAssignmentSubmissions",
        "20260303134706" => "DataFixup::AddAttachmentAssociationsToAllAssets",
        "20260327005556" => "DataFixup::AddAttachmentAssociationsToAssets",
        _ if !permissions.is_empty() => {
            for permission in permissions {
                let pm = Method::on_module("DataFixup::AddRoleOverridesForNewPermission", "run")
                    .arg(R::Symbol(old.into()))
                    .arg(R::Symbol((*permission).into()));
                send(db, pm, opts.clone()).await?;
            }
            return Ok(true);
        }
        _ => return Ok(false),
    };
    opts.strand = match version {
        "20260219210047" => Strand::N("long_datafixups".into(), None),
        "20260331183954" => Strand::None,
        _ => Strand::N(module.into(), Some(server_id(db).await?)),
    };
    if version == "20260327005556" {
        let mut last = 0i64;
        loop {
            let ids:Vec<i64>=query_scalar("SELECT id FROM courses WHERE id>$1 AND (syllabus_body LIKE '%/files/%' OR syllabus_body LIKE '%/media_attachments_iframe/%') ORDER BY id LIMIT 1000").bind(last).fetch_all(&mut *db).await?;
            let Some(&end) = ids.last() else { break };
            last = end;
            let pm = Method::on_module(module, "process_model_and_create_attachment_association")
                .arg(R::Class("Course".into()))
                .arg(R::Symbol("syllabus_body".into()))
                .arg(R::Array(ids.into_iter().map(R::Int).collect()));
            send(db, pm, opts.clone()).await?;
        }
    } else {
        send(db, Method::on_module(module, "run"), opts).await?;
    }
    Ok(true)
}

pub async fn initial(db: &mut PgConnection) -> Result<()> {
    let shard = shard(db).await?;
    let (job, opts) = ruby::course_recompute_student_scores(0, 0, None, None, true, Some(shard));
    enqueue_job(db, &job, &opts, chrono::Utc::now().naive_utc()).await?;
    let brands: Vec<String> =
        query_scalar("SELECT brand_config_md5 FROM shared_brand_configs ORDER BY id")
            .fetch_all(&mut *db)
            .await?;
    for key in brands {
        crate::invalidate(&format!("rails80:brand_configs/{shard}/{key}"))?;
        let target = ruby::Target::ActiveRecordKey {
            class: "BrandConfig".into(),
            key: key.clone(),
        };
        let opts = RubyOptions {
            singleton: Some(format!("brand_config_clear_caches_{shard}_{key}")),
            ..Default::default()
        };
        send(db, Method::new(target, "clear_dependent_caches"), opts).await?;
    }
    Ok(())
}

async fn brand_caches(db: &mut PgConnection, digest: &str) -> Result<()> {
    let keys:Vec<String>=query_scalar("WITH RECURSIVE tree(md5) AS (SELECT md5 FROM brand_configs WHERE md5=$1 UNION SELECT b.md5 FROM brand_configs b JOIN tree t ON t.md5=b.parent_md5) SELECT md5 FROM tree")
        .bind(digest).fetch_all(&mut *db).await?;
    for key in &keys {
        if key != digest {
            crate::invalidate(&format!("rails80:brand_configs/{key}/css_and_js_overrides"))?;
        }
    }
    let accounts:Vec<i64>=query_scalar("SELECT id FROM accounts WHERE brand_config_md5=ANY($1) UNION SELECT account_id FROM shared_brand_configs WHERE account_id IS NOT NULL AND brand_config_md5=ANY($1)").bind(keys).fetch_all(&mut *db).await?;
    let shard_id = shard(db).await?;
    for account in accounts {
        crate::invalidate(&format!(
            "{{cache_register/accounts/{}}}/brand_config",
            canvas_db::shards::global_id(shard_id, account)
        ))?;
    }
    Ok(())
}
