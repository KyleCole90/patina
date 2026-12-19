//! ContextExternalTool 1.1 → 1.3 upgrades share item writers with installs.
use super::{Call, Env, JobError, R, dates::field, small_jobs::service};
use canvas_core::yaml;
use canvas_db::lti_rows::{self as db, UpgradeCandidate};
use canvas_jobs::{
    progress,
    queue::{Strand, priority},
    ruby::{self, PerformableMethod, RubyJob, RubyOptions},
};

async fn schedule(
    env: &Env<'_>,
    tool: i64,
    legacy: i64,
    name: &str,
    args: Vec<R>,
) -> Result<(), JobError> {
    let method = PerformableMethod::on_record("ContextExternalTool", tool, name).args(args);
    let opts = RubyOptions {
        priority: priority::LOW,
        strand: Strand::N(
            "ContextExternalTool#migrate_content_to_1_3".into(),
            Some(legacy.to_string()),
        ),
        shard_id: ruby::shard_id_from_default(env.current_shard_id().await?),
        ..Default::default()
    };
    let mut conn = env.pool.acquire().await?;
    ruby::enqueue(
        &mut conn,
        &RubyJob::PerformableMethod(method),
        &opts,
        env.now(),
    )
    .await
    .map_err(|e| JobError::new(format!("{e:?}")))?;
    Ok(())
}

async fn start(env: &Env<'_>, tool: &db::ExternalToolRow, legacy: i64) -> Result<(), JobError> {
    let ctx = tool
        .context_id
        .ok_or_else(|| JobError::not_found("Tool context"))?;
    let course = (tool.context_type.as_deref() == Some("Course")).then_some(ctx);
    let account = if course.is_some() {
        db::find_course(env.pool, ctx)
            .await?
            .ok_or_else(|| JobError::not_found("Course"))?
            .account_id
    } else {
        ctx
    };
    let items =
        db::upgrade_candidates(env.pool, legacy, course, account, tool.root_account_id).await?;
    let mut count = 1;
    for block in items.chunk_by(|x, y| x.kind == y.kind && x.direct == y.direct) {
        let class = match block[0].kind.as_str() {
            "assignment" => "Assignment",
            "module" => "ContentTag",
            _ => "ExternalToolCollaboration",
        };
        for chunk in block.chunks(1000) {
            count += 1;
            if env.local {
                let call = service(env, tool.root_account_id).await?;
                canvas_web_lti::routes::lti::upgrade_batch(&call, tool, Some(legacy), chunk)
                    .await
                    .map_err(|e| JobError::new(e.0))?;
            } else {
                let ids = R::Array(chunk.iter().map(|v| R::Int(v.id)).collect());
                let kind = R::Class(class.into());
                let (name, args) = if chunk[0].direct {
                    ("prepare_direct_batch_for_migration", vec![ids, kind])
                } else {
                    (
                        "prepare_indirect_batch_for_migration",
                        vec![R::Int(legacy), ids, kind],
                    )
                };
                schedule(env, tool.id, legacy, name, args).await?;
            }
        }
    }
    let mut conn = env.pool.acquire().await?;
    let task = progress::create(
        &mut conn,
        "migrate_content_to_1_3",
        "ContextExternalTool",
        tool.id,
        None,
        env.now(),
    )
    .await?;
    let result = R::Hash(vec![
        (R::Symbol("total_batches".into()), R::Int(count)),
        (R::Symbol("tool_id".into()), R::Int(legacy)),
    ]);
    progress::set_results(&mut conn, task.id, &yaml::encode_ruby(&result), env.now()).await?;
    if env.local {
        db::complete_upgrade(&mut conn, task.id, env.now()).await?;
    } else {
        drop(conn);
        schedule(
            env,
            tool.id,
            legacy,
            "mark_migration_completed",
            vec![R::Int(task.id)],
        )
        .await?;
    }
    Ok(())
}

async fn batch(
    env: &Env<'_>,
    tool: &db::ExternalToolRow,
    legacy: Option<i64>,
    ids: &[R],
    class: &str,
) -> Result<(), JobError> {
    let ids: Vec<i64> = ids
        .iter()
        .filter_map(|v| match v {
            R::Int(i) => Some(*i),
            _ => None,
        })
        .collect();
    let query=match class{
        "Assignment"=>"SELECT 'assignment' AS kind,$2 AS direct,a.id,a.context_id AS course_id,false AS migrated,
            (SELECT url FROM content_tags WHERE context_type='Assignment' AND context_id=a.id AND content_type='ContextExternalTool' ORDER BY id LIMIT 1) AS url
            FROM assignments a WHERE a.id=ANY($1) ORDER BY id",
        "ContentTag"=>"SELECT 'module' AS kind,$2 AS direct,id,context_id AS course_id,false AS migrated,url FROM content_tags WHERE id=ANY($1) ORDER BY id",
        "ExternalToolCollaboration" if legacy.is_none()=>return Ok(()),
        "ExternalToolCollaboration"=>"SELECT 'collaboration' AS kind,$2 AS direct,id,context_id AS course_id,resource_link_lookup_uuid IS NOT NULL AS migrated,url FROM collaborations WHERE type='ExternalToolCollaboration' AND id=ANY($1) ORDER BY id",
        _=>return Err(JobError::new("Invalid upgrade content type")),
    };
    let items: Vec<UpgradeCandidate> = sqlx::query_as(query)
        .bind(ids)
        .bind(legacy.is_none())
        .fetch_all(env.pool)
        .await?;
    let call = service(env, tool.root_account_id).await?;
    canvas_web_lti::routes::lti::upgrade_batch(&call, tool, legacy, &items)
        .await
        .map_err(|e| JobError::new(e.0))
}

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let R::ActiveRecord { id, .. } = &call.receiver else {
        return Err(JobError::new("Missing tool"));
    };
    if call.tag.starts_with("DeveloperKey#") {
        return key(env, *id, &call.args).await;
    }
    let tool = db::find_external_tool(env.pool, *id)
        .await?
        .ok_or_else(|| JobError::not_found("ContextExternalTool"))?;
    match (call.method.as_str(), call.args.as_slice()) {
        ("migrate_content_to_1_3", [R::Int(old)]) => start(env, &tool, *old).await,
        ("migrate_content_to_1_3", [R::Nil]) => start(env, &tool, *id).await,
        ("prepare_direct_batch_for_migration", [R::Array(ids), R::Class(class)]) => {
            batch(env, &tool, None, ids, class).await
        }
        ("prepare_indirect_batch_for_migration", [R::Int(old), R::Array(ids), R::Class(class)]) => {
            batch(env, &tool, Some(*old), ids, class).await
        }
        ("mark_migration_completed", [R::Int(pid)]) => {
            let mut conn = env.pool.acquire().await?;
            db::complete_upgrade(&mut conn, *pid, env.now()).await?;
            Ok(())
        }
        _ => Err(JobError::new("Invalid tool migration arguments")),
    }
}

async fn key(env: &Env<'_>, id: i64, args: &[R]) -> Result<(), JobError> {
    let [options, method, account, time] = args else {
        return Err(JobError::new("Missing tool management options"));
    };
    let mut opts = RubyOptions::default();
    if let Some(R::Int(n)) = field(options, "priority") {
        opts.priority = *n as i32;
    }
    if let Some(R::Int(n)) = field(options, "max_attempts") {
        opts.max_attempts = *n as i32;
    }
    if let Some(R::Array(values)) = field(options, "n_strand")
        && let [R::Str(name), value] = values.as_slice()
    {
        let value = match value {
            R::Int(n) => Some(n.to_string()),
            R::Str(s) => Some(s.clone()),
            _ => None,
        };
        opts.strand = Strand::N(name.clone(), value);
    }
    let job = RubyJob::PerformableMethod(
        PerformableMethod::on_record("DeveloperKey", id, "manage_external_tools_on_shard")
            .args(vec![method.clone(), account.clone(), time.clone()])
            .sender(if env.local {
                ruby::Sender::SelfObject
            } else {
                ruby::Sender::Bypass
            }),
    );
    // Both methods end in `rescue; raise Delayed::RetriableError`: any
    // failure while enqueueing retries the job with the bare class message.
    enqueue_on_shards(env, &job, opts)
        .await
        .map_err(|e| JobError::retriable("Delayed::RetriableError").caused_by(&e))
}

async fn enqueue_on_shards(env: &Env<'_>, job: &RubyJob, mut opts: RubyOptions) -> Result<(), JobError> {
    let mut conn = env.pool.acquire().await?;
    let shards:Vec<i64>=sqlx::query_scalar("SELECT id FROM switchman_shards WHERE database_server_id IS NULL OR \"default\" ORDER BY id").fetch_all(&mut *conn).await?;
    let targets = if shards.is_empty() { vec![0] } else { shards };
    for shard in targets {
        opts.shard_id = ruby::shard_id_from_default(shard);
        ruby::enqueue(&mut conn, job, &opts, env.now())
            .await
            .map_err(|e| JobError::new(format!("{e:?}")))?;
    }
    Ok(())
}
