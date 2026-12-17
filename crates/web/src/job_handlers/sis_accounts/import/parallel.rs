//! ImportRefactored queues one importer type at a time. Segment completion
//! and the decision to advance are serialized by the batch row lock.
use super::super::{
    RubyOptions, Strand,
    bulk::{field, record},
    priority,
    restore::put,
    ruby,
};
use super::*;

const CLASS: &str = "SIS::CSV::ImportRefactored";
fn record_value(class: &str, id: i64) -> R {
    R::ActiveRecord {
        class: class.into(),
        id,
    }
}

pub(super) fn plural(kind: &str) -> String {
    match kind {
        "group_category" => "group_categories".into(),
        "institutional_tag_category" => "institutional_tag_categories".into(),
        "grade_publishing_results" => kind.into(),
        _ => format!("{kind}s"),
    }
}

async fn enqueue(
    env: &Env<'_>,
    shard: Option<i64>,
    method: PerformableMethod,
    mut opts: RubyOptions,
) -> Result<(), JobError> {
    let active = active_shard(env, shard).await?;
    opts.shard_id = ruby::shard_id_from_default(active);
    let ctrl = env.login_pool();
    let mut tx = canvas_db::shards::job_transaction(&ctrl).await?;
    ruby::enqueue(&mut tx, &RubyJob::PerformableMethod(method), &opts, env.now())
        .await
        .map_err(|e| JobError::new(format!("{e:?}")))?;
    tx.commit().await?;
    Ok(())
}

pub(super) async fn requeue(env: &Env<'_>, account: i64, shard: Option<i64>) -> Result<(), JobError> {
    let ctrl = env.login_pool();
    let delay = canvas_db::settings::get(&ctrl, "sis_batch_process_start_delay")
        .await?
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or_default();
    let at = (delay > 0.).then(|| env.now() + chrono::TimeDelta::milliseconds((delay * 1000.) as i64));
    let active = active_shard(env, shard).await?;
    let job = RubyJob::SisBatchWork(
        PerformableMethod::on_class("SisBatch", "process_all_for_account").arg(record_value("Account", account)),
    );
    let opts = RubyOptions {
        priority: priority::LOW,
        max_attempts: 1,
        singleton: Some(format!("sis_batch:account:{}", global_id(active, account))),
        run_at: at,
        shard_id: ruby::shard_id_from_default(active),
        ..Default::default()
    };
    let mut tx = canvas_db::shards::job_transaction(&ctrl).await?;
    ruby::enqueue(&mut tx, &job, &opts, env.now())
        .await
        .map_err(|e| JobError::new(format!("{e:?}")))?;
    tx.commit().await?;
    Ok(())
}

impl Batch {
    pub(super) async fn schedule(
        &mut self,
        env: &Env<'_>,
        files: &[files::Input],
        total: usize,
        size: usize,
        segments: Vec<(R, R)>,
    ) -> Result<(), JobError> {
        let mut rows = vec![];
        let mut headers = vec![];
        for &(kind, _) in csv_file::TYPES {
            let mut count = 0;
            let mut names = Vec::new();
            for item in files.iter().filter(|item| item.meta.kind == kind) {
                count += item.meta.row_count;
                for h in &item.meta.headers {
                    let pair = (R::Str(h.clone()), R::Bool(true));
                    if !names.contains(&pair) {
                        names.push(pair);
                    }
                }
            }
            rows.push((R::Symbol(kind.into()), R::Int(count as i64)));
            headers.push((
                R::Symbol(kind.into()),
                R::Object {
                    class: "Set".into(),
                    ivars: vec![(R::Str("hash".into()), R::Hash(names))],
                },
            ));
        }
        let opt = |key| self.options.get(key).cloned().map(R::from).unwrap_or(R::Nil);
        let ctrl = env.login_pool();
        let pause = canvas_db::settings::get(&ctrl, "sis_batch_pause_duration")
            .await?
            .and_then(|s| s.parse().ok())
            .unwrap_or(0.);
        let attrs = vec![
            ("root_account", record_value("Account", self.root)),
            ("rows", R::Hash(rows)),
            ("headers", R::Hash(headers)),
            ("batch", record_value("SisBatch", self.id)),
            ("logger", R::Nil),
            ("override_sis_stickiness", opt("override_sis_stickiness")),
            ("add_sis_stickiness", opt("add_sis_stickiness")),
            ("clear_sis_stickiness", opt("clear_sis_stickiness")),
            ("previous_diff_import", R::Nil),
            ("read_only", R::Nil),
            ("total_rows", R::Int(total as i64)),
            ("current_row", R::Int(0)),
            ("current_row_for_pause_vars", R::Int(0)),
            ("progress_multiplier", R::Int(1)),
            ("progress_offset", R::Int(0)),
            ("pending", R::Bool(false)),
            ("finished", R::Bool(false)),
            ("rows_for_parallel", R::Int(size as i64)),
            ("pause_duration", R::Float(pause)),
            ("tmp_dirs", R::Array(vec![])),
            ("parallel_importers", R::Hash(segments)),
            ("run_immediately", R::Bool(false)),
        ];
        let object = R::Object {
            class: CLASS.into(),
            ivars: attrs.into_iter().map(|(k, v)| (R::Str(k.into()), v)).collect(),
        };
        sqlx::query("UPDATE sis_batches SET data=$2,updated_at=$3 WHERE id=$1")
            .bind(self.id)
            .bind(yaml::encode(&self.data))
            .bind(env.now())
            .execute(env.pool)
            .await?;
        self.advance(env, &object).await
    }

    async fn queue_segment(
        &self,
        env: &Env<'_>,
        object: &R,
        kind: &str,
        id: i64,
        attempt: u32,
    ) -> Result<(), JobError> {
        let R::Object { ivars, .. } = object else {
            return Err(JobError::new("Invalid parallel importer"));
        };
        let mut method = PerformableMethod::on_object(CLASS, ivars.clone(), "run_parallel_importer")
            .permanent_fail_cb("fail_with_error!");
        if env.local {
            method = method.sender(ruby::Sender::SelfObject);
        }
        let root = self
            .data
            .get("strand_account_id")
            .and_then(V::as_i64)
            .unwrap_or(self.root);
        let active = active_shard(env, self.shard).await?;
        let strand = if kind == "account" {
            Strand::One(format!("sis_account_import:{}", global_id(active, self.root)))
        } else {
            Strand::N("sis_parallel_import".into(), Some(global_id(active, root).to_string()))
        };
        let mut opts = RubyOptions {
            priority: priority::LOW,
            max_attempts: 5,
            strand,
            ..Default::default()
        };
        if attempt == 0 {
            method = method.arg(R::Int(id));
        } else {
            method = method
                .arg(record_value("ParallelImporter", id))
                .kwarg("attempt", R::Int(attempt.into()));
            opts.run_at = Some(env.now() + chrono::TimeDelta::seconds(3_i64.pow(attempt)));
        }
        enqueue(env, self.shard, method, opts).await
    }

    async fn advance(&mut self, env: &Env<'_>, object: &R) -> Result<(), JobError> {
        let completed = self
            .data
            .get("completed_importers")
            .and_then(V::as_array)
            .unwrap_or_default();
        for &(kind, _) in csv_file::TYPES {
            if completed.contains(&V::Symbol(kind.into())) {
                continue;
            }
            let Some(R::Array(ids)) = field(object, "parallel_importers").and_then(|v| field(v, kind)) else {
                continue;
            };
            let mut queued:Vec<i64>=sqlx::query_scalar("UPDATE parallel_importers SET workflow_state='queued' WHERE sis_batch_id=$1 AND importer_type=$2 AND workflow_state='pending' RETURNING id")
                .bind(self.id).bind(kind).fetch_all(env.pool).await?;
            if queued.len() != ids.len() {
                return Err(JobError::new("state mismatch error queuing parallel import jobs"));
            }
            queued.sort_unstable();
            for id in queued {
                self.queue_segment(env, object, kind, id, 0).await?;
            }
            return Ok(());
        }
        if sqlx::query_scalar::<_, bool>("SELECT coalesce(batch_mode,false) FROM sis_batches WHERE id=$1")
            .bind(self.id)
            .fetch_one(env.pool)
            .await?
        {
            let ctrl = env.login_pool();
            let attempts = canvas_db::settings::get(&ctrl, "sis_import_cleanup_batch_attempts")
                .await?
                .and_then(|s| s.parse().ok())
                .unwrap_or(1);
            let mut method = PerformableMethod::on_record("SisBatch", self.id, "do_batch_end_work").arg(R::Bool(true));
            if env.local {
                method = method.sender(ruby::Sender::SelfObject);
            }
            return enqueue(
                env,
                self.shard,
                method,
                RubyOptions {
                    priority: priority::LOW,
                    max_attempts: attempts,
                    ..Default::default()
                },
            )
            .await;
        }
        self.finish(env, true).await
    }

    async fn run(&mut self, env: &Env<'_>, call: &Call) -> Result<(), JobError> {
        let id = match call.args.first() {
            Some(R::Int(id)) => *id,
            arg => record(arg, "ParallelImporter")?,
        };
        let (kind,att,index,size,state):(String,i64,i64,i64,String)=sqlx::query_as("SELECT importer_type,attachment_id,index::bigint,batch_size::bigint,workflow_state FROM parallel_importers WHERE id=$1 AND sis_batch_id=$2")
            .bind(id).bind(self.id).fetch_one(env.pool).await?;
        if state == "completed" {
            return Ok(());
        }
        let mut attempt = match call.keyword("attempt") {
            Some(R::Int(n)) => *n as u32,
            _ => 0,
        };
        let mut retry = state == "retry";
        loop {
            if sqlx::query_scalar::<_, bool>("SELECT workflow_state='aborted' FROM sis_batches WHERE id=$1")
                .bind(self.id)
                .fetch_one(env.pool)
                .await?
            {
                sqlx::query(
                    "UPDATE parallel_importers SET workflow_state='aborted',ended_at=$2,updated_at=$2 WHERE id=$1",
                )
                .bind(id)
                .bind(env.now())
                .execute(env.pool)
                .await?;
                return Ok(());
            }
            let outcome = async {
                let (name, path) = files::attachment_path(env, att).await?;
                let meta = csv_file::inspect_path(&path, true)
                    .map_err(JobError::new)?
                    .filter(|f| f.kind == kind)
                    .ok_or_else(|| JobError::new("Empty file"))?;
                self.segment(env, id, &name, &path, &meta, index as usize, size as usize).await
            }
            .await;
            let Err(error) = outcome else {
                break;
            };
            if retry && attempt >= 3 {
                sqlx::query(
                    "UPDATE parallel_importers SET workflow_state='failed',ended_at=$2,updated_at=$2 WHERE id=$1",
                )
                .bind(id)
                .bind(env.now())
                .execute(env.pool)
                .await?;
                self.error(env, None, &error.message, true).await?;
                return self.finish(env, false).await;
            }
            sqlx::query("UPDATE parallel_importers SET workflow_state=$2 WHERE id=$1")
                .bind(id)
                .bind(if retry { "queued" } else { "retry" })
                .execute(env.pool)
                .await?;
            if retry {
                attempt += 1;
                if !env.local {
                    return self.queue_segment(env, &call.receiver, &kind, id, attempt).await;
                }
            }
            retry = !retry;
        }
        let mut tx = env.pool.begin().await?;
        let raw: Option<String> =
            sqlx::query_scalar("SELECT data FROM sis_batches WHERE id=$1 AND workflow_state='importing' FOR UPDATE")
                .bind(self.id)
                .fetch_optional(&mut *tx)
                .await?;
        let Some(raw) = raw else {
            return Ok(());
        };
        self.data = hash(Some(&raw))?;
        let (done,total,outstanding,count):(i64,i64,i64,i64)=sqlx::query_as("SELECT count(*) FILTER(WHERE workflow_state='completed'),count(*),
            count(*) FILTER(WHERE importer_type=$2 AND workflow_state IN ('queued','running','retry')),
            coalesce(sum(rows_processed) FILTER(WHERE importer_type=$2),0)::bigint FROM parallel_importers WHERE sis_batch_id=$1")
            .bind(self.id).bind(&kind).fetch_one(&mut *tx).await?;
        let mut completed = self
            .data
            .get("completed_importers")
            .and_then(V::as_array)
            .unwrap_or_default()
            .to_vec();
        let advance = outstanding == 0 && !completed.contains(&V::Symbol(kind.clone()));
        if advance {
            completed.push(V::Symbol(kind.clone()));
            put(&mut self.data, "completed_importers", V::Array(completed))?;
            let mut counts = self.data.get("counts").cloned().unwrap_or(V::Hash(vec![]));
            put(&mut counts, &plural(&kind), V::Int(count))?;
            put(&mut self.data, "counts", counts)?;
        }
        sqlx::query("UPDATE sis_batches SET data=$2,progress=$3,updated_at=$4 WHERE id=$1")
            .bind(self.id)
            .bind(yaml::encode(&self.data))
            .bind(((done * 100 + total / 2) / total).min(99) as i32)
            .bind(env.now())
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        if advance {
            self.advance(env, &call.receiver).await?;
        }
        Ok(())
    }
}

async fn load(env: &Env<'_>, id: i64, job: i64, shard: Option<i64>) -> Result<Batch, JobError> {
    let (root, data, options): (i64, Option<String>, Option<String>) =
        sqlx::query_as("SELECT account_id,data,options FROM sis_batches WHERE id=$1")
            .bind(id)
            .fetch_optional(env.pool)
            .await?
            .ok_or_else(|| JobError::not_found("SisBatch"))?;
    Ok(Batch {
        id,
        job,
        root,
        shard,
        data: hash(data.as_deref())?,
        options: hash(options.as_deref())?,
    })
}

pub(in crate::job_handlers::sis_accounts) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    match call.method.as_str() {
        "process_all_for_account" => process_account(env, call).await,
        "run_parallel_importer" => {
            let id = record(field(&call.receiver, "batch"), "SisBatch")?;
            load(env, id, call.job_id, call.shard_id).await?.run(env, call).await
        }
        "do_batch_end_work" => {
            let id = record(Some(&call.receiver), "SisBatch")?;
            load(env, id, call.job_id, call.shard_id)
                .await?
                .finish(env, matches!(call.args.first(), Some(R::Bool(true))))
                .await
        }
        "process_without_send_later" => {
            let id = record(Some(&call.receiver), "SisBatch")?;
            let mut batch = load(env, id, call.job_id, call.shard_id).await?;
            let att: Option<i64> = sqlx::query_scalar(
                "UPDATE sis_batches SET workflow_state='importing',progress=0,started_at=$2,updated_at=$2,
                job_ids=array_append(job_ids,$3) WHERE id=$1 AND workflow_state='created' RETURNING attachment_id",
            )
            .bind(id)
            .bind(env.now())
            .bind(call.job_id)
            .fetch_optional(env.pool)
            .await?;
            if let Some(att) = att {
                batch.process(env, att).await?;
            } else {
                sqlx::query("UPDATE sis_batches SET progress=100 WHERE id=$1 AND workflow_state='aborted'")
                    .bind(id)
                    .execute(env.pool)
                    .await?;
            }
            Ok(())
        }
        _ => Err(JobError::new("Unknown SIS job")),
    }
}

pub(in crate::job_handlers::sis_accounts) async fn failure(
    env: &Env<'_>,
    call: &Call,
    error: &JobError,
) -> Result<(), JobError> {
    if call.method == "run_parallel_importer" {
        let id = record(field(&call.receiver, "batch"), "SisBatch")?;
        let mut batch = load(env, id, call.job_id, call.shard_id).await?;
        batch.error(env, None, &error.message, true).await?;
        return batch.finish(env, false).await;
    }
    let account = record(call.args.first(), "Account")?;
    let ids:Vec<i64>=sqlx::query_scalar("SELECT id FROM sis_batches WHERE account_id=$1 AND workflow_state IN ('importing','cleanup_batch') ORDER BY id")
        .bind(account).fetch_all(env.pool).await?;
    for id in ids {
        load(env, id, call.job_id, call.shard_id).await?.finish(env, false).await?;
    }
    let active = active_shard(env, call.shard_id).await?;
    let method = PerformableMethod::on_record("Account", account, "update_account_associations");
    enqueue(
        env,
        call.shard_id,
        method,
        RubyOptions {
            priority: priority::LOW,
            singleton: Some(format!("account:update_account_associations:{}", global_id(active, account))),
            ..Default::default()
        },
    )
    .await
}
