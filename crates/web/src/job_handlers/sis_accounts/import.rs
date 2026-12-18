//! SIS::CSV::ImportRefactored. Each segment reads rows by their zero-based
//! index in one attachment. Diagnostics use one-based CSV line numbers.
mod cleanup;
mod csv_file;
mod enrollment;
mod files;
pub(super) mod global_lookups;
mod groups;
mod identity;
pub(super) mod parallel;
mod structure;
mod tags;
mod teaching;
use super::{Call, Env, JobError, PerformableMethod, R, RubyJob};
use canvas_core::yaml::{self, Value as V};
use canvas_web_core::file_store;
use csv_file::FileMeta;

pub(super) fn control_pool(env: &Env<'_>) -> sqlx::PgPool {
    env.login_pool()
}

pub(in crate::job_handlers::sis_accounts) async fn active_shard(
    env: &Env<'_>,
    shard: Option<i64>,
) -> Result<i64, JobError> {
    if let Some(id) = shard.or_else(|| env.shard_id()) {
        return Ok(id);
    }
    let ctrl = env.login_pool();
    Ok(canvas_db::default_shard_id(&ctrl).await?)
}

pub(in crate::job_handlers::sis_accounts) fn global_id(shard: i64, id: i64) -> i64 {
    if shard == 0 || id / canvas_core::id::IDS_PER_SHARD != 0 {
        id
    } else {
        shard * canvas_core::id::IDS_PER_SHARD + id
    }
}

struct Row<'a> {
    file: &'a FileMeta,
    fields: &'a [String],
    line: usize,
    name: &'a str,
    batch: i64,
    root: i64,
    shard: Option<i64>,
    options: &'a V,
}

impl Row<'_> {
    fn get(&self, key: &str) -> &str {
        self.file.value(self.fields, key)
    }
    fn optional(&self, key: &str) -> Option<&str> {
        let v = self.get(key);
        (!v.is_empty()).then_some(v)
    }
    fn enabled(&self, key: &str) -> bool {
        matches!(self.options.get(key), Some(V::Bool(true)))
    }

    fn csv_row_info(&self) -> Result<String, JobError> {
        let mut csv = csv::Writer::from_writer(Vec::new());
        let mut values: Vec<_> = self.fields.iter().map(String::as_str).collect();
        values.resize(values.len().max(self.file.headers.len()), "");
        let line = self.line.to_string();
        values.push(&line);
        csv.write_record(values).map_err(|e| JobError::new(e.to_string()))?;
        String::from_utf8(csv.into_inner().map_err(|e| JobError::new(e.to_string()))?)
            .map_err(|e| JobError::new(e.to_string()))
    }

    async fn insert_warning(&self, env: &Env<'_>, message: &str, info: String) -> Result<bool, JobError> {
        sqlx::query(
            "INSERT INTO sis_batch_errors(sis_batch_id,root_account_id,file,message,row,row_info,failure,created_at)
          VALUES($1,$2,$3,$4,$5,$6,false,$7)",
        )
        .bind(self.batch)
        .bind(self.root)
        .bind(self.name)
        .bind(message)
        .bind(self.line as i32)
        .bind(info)
        .bind(env.now())
        .execute(env.pool)
        .await?;
        Ok(false)
    }

    async fn warning(&self, env: &Env<'_>, message: impl AsRef<str>) -> Result<bool, JobError> {
        // SIS::Models::User only exposes the fields on its diagnostic allowlist.
        // In particular, never put passwords or hashes in a batch error.
        let info = if matches!(self.file.kind, "user" | "login") {
            let keys = if self.file.kind == "login" {
                "existing_user_id existing_integration_id existing_canvas_user_id root_account_id user_id login_id status email integration_id authentication_provider_id"
            } else {
                "user_id login_id status first_name last_name email integration_id short_name full_name sortable_name canvas_password_notification authentication_provider_id declared_user_type home_account"
            };
            let fields = keys
                .split_whitespace()
                .map(|key| {
                    let value = match key {
                        "root_account_id" => self.optional("root_account"),
                        "status" if self.file.kind == "login" => Some("active"),
                        _ => self.optional(key),
                    };
                    (V::Symbol(key.into()), value.map(|v| V::Str(v.into())).unwrap_or(V::Nil))
                })
                .collect();
            canvas_web_core::api::raised::ruby_inspect_yaml(&V::Array(vec![V::Hash(fields)]))
        } else {
            self.csv_row_info()?
        };
        self.insert_warning(env, message.as_ref(), info).await
    }

    async fn csv_warning(&self, env: &Env<'_>, message: impl AsRef<str>) -> Result<bool, JobError> {
        let info = self.csv_row_info()?;
        self.insert_warning(env, message.as_ref(), info).await
    }

    async fn enrollment_warning(
        &self,
        env: &Env<'_>,
        start: Option<canvas_web_core::time_parse::WideTime>,
        end: Option<canvas_web_core::time_parse::WideTime>,
        message: impl AsRef<str>,
    ) -> Result<bool, JobError> {
        let fmt_str = |v: Option<&str>| match v {
            Some(s) => canvas_web_core::api::raised::ruby_inspect_yaml(&V::Str(s.into())),
            None => "nil".into(),
        };
        let fmt_time = |t: Option<canvas_web_core::time_parse::WideTime>| match t {
            Some(w) => format!("{:04}-{} UTC +00:00", w.year, w.representative.format("%m-%d %H:%M:%S.%9f")),
            None => "nil".into(),
        };
        let info = format!(
            "[{{course_id: {}, section_id: {}, user_id: {}, user_integration_id: {}, role: {}, status: {}, associated_user_id: {}, temporary_enrollment_source_user_id: {}, root_account_id: {}, role_id: {}, limit_section_privileges: {}, notify: {}, start_date: {}, end_date: {}}}]",
            fmt_str(self.optional("course_id")),
            fmt_str(self.optional("section_id")),
            fmt_str(self.optional("user_id")),
            fmt_str(self.optional("user_integration_id")),
            fmt_str(self.optional("role")),
            fmt_str(self.optional("status")),
            fmt_str(self.optional("associated_user_id")),
            fmt_str(self.optional("temporary_enrollment_source_user_id")),
            fmt_str(self.optional("root_account")),
            fmt_str(self.optional("role_id")),
            fmt_str(self.optional("limit_section_privileges")),
            fmt_str(self.optional("notify")),
            fmt_time(start),
            fmt_time(end),
        );
        self.insert_warning(env, message.as_ref(), info).await
    }

    async fn change(
        &self,
        conn: &mut sqlx::PgConnection,
        kind: &str,
        id: i64,
        previous: Option<&str>,
        state: &str,
        now: chrono::NaiveDateTime,
    ) -> Result<(), JobError> {
        if previous != Some(state) {
            sqlx::query(
                "INSERT INTO sis_batch_roll_back_data(sis_batch_id,context_type,context_id,previous_workflow_state,
                        updated_workflow_state,batch_mode_delete,workflow_state,created_at,updated_at)
                        VALUES($1,$2,$3,$4,$5,false,'active',$6,$6)",
            )
            .bind(self.batch)
            .bind(kind)
            .bind(id)
            .bind(previous.unwrap_or("non-existent"))
            .bind(state)
            .bind(now)
            .execute(conn)
            .await?;
        }
        Ok(())
    }

    async fn apply(&self, env: &Env<'_>, favorites: &mut Vec<i64>) -> Result<bool, JobError> {
        match self.file.kind {
            "group_category" | "group" | "differentiation_tag" | "differentiation_tag_set" => {
                groups::group(env, self).await
            }
            "user" | "login" => identity::user(env, self).await,
            "admin" => identity::admin(env, self).await,
            "user_observer" => identity::observer(env, self).await,
            "change_sis_id" => identity::change_id(env, self).await,
            "course" | "abstract_course" => teaching::course(env, self).await,
            "section" => teaching::section(env, self).await,
            "xlist" => teaching::xlist(env, self).await,
            "enrollment" => enrollment::apply(env, self, favorites).await,
            "group_membership" | "differentiation_tag_membership" => groups::membership(env, self).await,
            "account" => structure::account(env, self).await,
            "term" => structure::term(env, self).await,
            "institutional_tag_category" | "institutional_tag" | "institutional_tag_association" => {
                tags::apply(env, self).await
            }
            "grade_publishing_results" => structure::grade(env, self).await,
            kind => Err(JobError::new(format!("Unknown SIS importer {kind}"))),
        }
    }
}

fn hash(raw: Option<&str>) -> Result<V, JobError> {
    raw.map(yaml::decode)
        .transpose()
        .map_err(|e| JobError::new(e.to_string()))
        .map(|v| v.unwrap_or(V::Hash(vec![])))
}

struct Batch {
    id: i64,
    root: i64,
    shard: Option<i64>,
    job: i64,
    options: V,
    data: V,
}

impl Batch {
    async fn error(&self, env: &Env<'_>, name: Option<&str>, message: &str, failure: bool) -> Result<(), JobError> {
        sqlx::query(
            "INSERT INTO sis_batch_errors(sis_batch_id,root_account_id,file,message,failure,created_at)
            VALUES($1,$2,$3,$4,$5,$6)",
        )
        .bind(self.id)
        .bind(self.root)
        .bind(name)
        .bind(message)
        .bind(failure)
        .bind(env.now())
        .execute(env.pool)
        .await?;
        Ok(())
    }

    async fn finish(&mut self, env: &Env<'_>, success: bool) -> Result<(), JobError> {
        use super::restore::{put, statistics};
        let aborted = success && self.cleanup(env).await?;
        let mut counts = self.data.get("counts").cloned().unwrap_or(V::Hash(vec![]));
        let mut messages = [None, None];
        let mut totals = [0, 0];
        for (i, key) in ["error", "warning"].iter().enumerate() {
            let total: i64 =
                sqlx::query_scalar("SELECT count(*) FROM sis_batch_errors WHERE sis_batch_id=$1 AND failure=$2")
                    .bind(self.id)
                    .bind(i == 0)
                    .fetch_one(env.pool)
                    .await?;
            put(&mut counts, &format!("{key}_count"), V::Int(total))?;
            totals[i] = total;
            if total == 0 {
                continue;
            }
            let rows: Vec<(Option<String>, String)> = sqlx::query_as(
                "SELECT file,message FROM sis_batch_errors
                 WHERE sis_batch_id=$1 AND failure=$2 ORDER BY id LIMIT 24",
            )
            .bind(self.id)
            .bind(i == 0)
            .fetch_all(env.pool)
            .await?;
            let mut list: Vec<_> = rows
                .into_iter()
                .map(|(file, message)| V::Array(vec![file.map_or(V::Nil, V::Str), V::Str(message)]))
                .collect();
            if total > 24 {
                list.push(V::Array(vec![
                    V::Str(format!("and {} more {key}s that were not included", total - 24)),
                    V::Str(format!("Download the error file to see all {key}s.")),
                ]));
            }
            messages[i] = Some(yaml::encode(&V::Array(list)));
        }
        let success = success && totals[0] == 0;
        let has_messages = totals != [0, 0];
        let state = if aborted {
            "aborted"
        } else {
            match (success, has_messages) {
                (true, false) => "imported",
                (true, true) => "imported_with_messages",
                (false, true) => "failed_with_messages",
                (false, false) => "failed",
            }
        };
        put(&mut self.data, "counts", counts)?;
        let mut tx = env.pool.begin().await?;
        statistics(&mut tx, self.id, &mut self.data, false).await?;
        let changed = sqlx::query(
            "UPDATE sis_batches SET workflow_state=$2, data=$3, updated_at=CASE WHEN workflow_state='cleanup_batch' AND progress=100 THEN updated_at ELSE $4 END, ended_at=$4,
            progress=CASE WHEN $5 THEN 100 ELSE progress END, processing_errors=$6, processing_warnings=$7
            WHERE id=$1 AND (workflow_state<>'aborted' OR $2='aborted')",
        )
        .bind(self.id)
        .bind(state)
        .bind(yaml::encode(&self.data))
        .bind(env.now())
        .bind(success)
        .bind(&messages[0])
        .bind(&messages[1])
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if changed != 0 && has_messages {
            let job = RubyJob::PerformableMethod(PerformableMethod::on_record(
                "SisBatch",
                self.id,
                "write_errors_to_file",
            ));
            if env.local {
                let call = Call::parse(self.job, self.shard, &job.tag(), &job.handler())?;
                let attachment = super::errors::write(env, &call).await?;
                sqlx::query("UPDATE sis_batches SET errors_attachment_id=$2 WHERE id=$1")
                    .bind(self.id)
                    .bind(attachment)
                    .execute(&mut *tx)
                    .await?;
            } else {
                let shard = active_shard(env, self.shard).await?;
                let opts = super::RubyOptions {
                    max_attempts: 5,
                    shard_id: super::ruby::shard_id_from_default(shard),
                    ..Default::default()
                };
                let ctrl = env.login_pool();
                let mut jtx = canvas_db::shards::job_transaction(&ctrl).await?;
                super::ruby::enqueue(&mut jtx, &job, &opts, env.now())
                    .await
                    .map_err(|e| JobError::new(format!("{e:?}")))?;
                jtx.commit().await?;
            }
        }
        tx.commit().await?;
        if self.data.get("running_immediately") == Some(&V::Bool(false))
            && sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT FROM sis_batches WHERE account_id=$1 AND workflow_state='created')",
            )
            .bind(self.root)
            .fetch_one(env.pool)
            .await?
        {
            parallel::requeue(env, self.root, self.shard).await?;
        }
        Ok(())
    }

    async fn segment(
        &self,
        env: &Env<'_>,
        segment: i64,
        name: &str,
        path: &std::path::Path,
        file: &FileMeta,
        index: usize,
        size: usize,
    ) -> Result<i64, JobError> {
        sqlx::query(
            "UPDATE parallel_importers SET started_at=$2,updated_at=$2,workflow_state='running',
            job_ids=CASE WHEN $3=ANY(job_ids) THEN job_ids ELSE array_append(job_ids,$3) END WHERE id=$1",
        )
        .bind(segment)
        .bind(env.now())
        .bind(self.job)
        .execute(env.pool)
        .await?;
        let mut count = 0i64;
        let mut favorites = Vec::new();
        let rows = csv_file::read_segment_rows(path, index, size).map_err(JobError::new)?;
        for (i, fields) in rows {
            if fields.iter().all(String::is_empty) {
                continue;
            }
            let row = Row {
                batch: self.id,
                root: self.root,
                shard: self.shard,
                file,
                fields: &fields,
                name,
                line: i + 2,
                options: &self.options,
            };
            if row.apply(env, &mut favorites).await? {
                count += 1;
            }
        }
        for ids in favorites.chunks(1000) {
            use super::{RubyOptions, Strand, priority, ruby};
            let shard = active_shard(env, self.shard).await?;
            let method = PerformableMethod::on_class("Enrollment", "batch_add_to_favorites")
                .arg(R::Array(ids.iter().copied().map(R::Int).collect()))
                .sender(if env.local {
                    ruby::Sender::Other
                } else {
                    ruby::Sender::Bypass
                });
            let opts = RubyOptions {
                priority: priority::LOW,
                max_attempts: 1,
                strand: Strand::One(format!("batch_add_to_favorites_{}", global_id(shard, self.root))),
                shard_id: ruby::shard_id_from_default(shard),
                ..Default::default()
            };
            let ctrl = env.login_pool();
            let mut tx = canvas_db::shards::job_transaction(&ctrl).await?;
            ruby::enqueue(&mut tx, &RubyJob::PerformableMethod(method), &opts, env.now())
                .await
                .map_err(|e| JobError::new(format!("{e:?}")))?;
            tx.commit().await?;
        }
        sqlx::query("UPDATE parallel_importers SET ended_at=$2,updated_at=$2,workflow_state='completed',rows_processed=$3 WHERE id=$1")
            .bind(segment).bind(env.now()).bind(count).execute(env.pool).await?;
        Ok(count)
    }

    async fn process(&mut self, env: &Env<'_>, attachment_id: i64) -> Result<(), JobError> {
        use super::restore::put;
        let Some(files) = self.prepare(env, attachment_id).await? else {
            return self.finish(env, true).await;
        };
        let mut supplied = Vec::new();
        let mut segments = Vec::new();
        let mut counts = V::Hash(vec![]);
        let mut completed = Vec::new();
        let ctrl = env.login_pool();
        let total = 1 + files.iter().map(|item| item.meta.row_count).sum::<usize>();
        let immediate = total
            <= canvas_db::settings::get(&ctrl, "sis_batch_parallelism_count_threshold")
                .await?
                .and_then(|s| s.parse().ok())
                .unwrap_or(50);
        let setting = canvas_db::settings::get(&ctrl, "sis_batch_rows_for_parallel").await?;
        let bounds: Vec<usize> = setting
            .as_deref()
            .unwrap_or("99,100,1000")
            .split(',')
            .filter_map(|s| s.parse().ok())
            .collect();
        let size = match bounds.as_slice() {
            &[jobs, min, max, ..] if jobs > 0 && min > 0 && max >= min => total.div_ceil(jobs).clamp(min, max),
            _ => total.div_ceil(99).clamp(100, 1000),
        };
        for &(kind, _) in csv_file::TYPES {
            let mut count = 0;
            let mut present = false;
            let mut ids = Vec::new();
            for item in files.iter().filter(|item| item.meta.kind == kind) {
                present = true;
                for index in (0..item.meta.row_count).step_by(size) {
                    let segment: i64 = sqlx::query_scalar(
                        "INSERT INTO parallel_importers
                        (sis_batch_id,attachment_id,importer_type,index,batch_size,workflow_state,created_at,updated_at)
                        VALUES($1,$2,$3,$4,$5,'pending',$6,$6) RETURNING id",
                    )
                    .bind(self.id)
                    .bind(item.id)
                    .bind(kind)
                    .bind(index as i64)
                    .bind(size as i64)
                    .bind(env.now())
                    .fetch_one(env.pool)
                    .await?;
                    if immediate {
                        count += self
                            .segment(env, segment, &item.name, &item.path, &item.meta, index, size)
                            .await?;
                        completed.push(V::Symbol(kind.into()));
                    } else {
                        ids.push(R::Int(segment));
                    }
                }
            }
            if present {
                supplied.push(V::Symbol(kind.into()));
            }
            if !ids.is_empty() {
                segments.push((R::Symbol(kind.into()), R::Array(ids)));
            }
            let plural = parallel::plural(kind);
            put(&mut counts, &plural, V::Int(count))?;
        }
        put(&mut self.data, "supplied_batches", V::Array(supplied))?;
        put(&mut self.data, "counts", counts)?;
        put(&mut self.data, "running_immediately", V::Bool(immediate))?;
        put(&mut self.data, "completed_importers", V::Array(completed))?;
        if !immediate {
            return self.schedule(env, &files, total, size, segments).await;
        }
        self.finish(env, true).await
    }
}

async fn process_account(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let account = super::bulk::record(call.args.first(), "Account")?;
    // `account.shard.activate`: a request on another shard enqueues the job
    // on its own shard with the account's global id
    let current = env.current_shard_id().await?;
    let global = canvas_db::shards::global_id(current, account);
    let home = global.div_euclid(canvas_core::id::IDS_PER_SHARD);
    if home != 0 && home != current {
        let local = global.rem_euclid(canvas_core::id::IDS_PER_SHARD);
        let login = env.login_pool();
        let pool = canvas_db::shards::shard_pool(&login, home).await?.ok_or_else(|| JobError::not_found("Shard"))?;
        let shard_env = Env { pool: &pool, flags: env.flags, local: env.local, now: env.now };
        let run = process_account_on(&shard_env, call, local, Some(home));
        return canvas_jobs::worker::on_shard(login, home, run).await;
    }
    process_account_on(env, call, account, call.shard_id).await
}

async fn process_account_on(env: &Env<'_>, call: &Call, account: i64, shard: Option<i64>) -> Result<(), JobError> {
    let start = env.now();
    let ctrl = env.login_pool();
    let limit = canvas_db::settings::get(&ctrl, "max_time_per_sis_batch")
        .await?
        .and_then(|s| s.parse().ok())
        .unwrap_or(60);
    loop {
        let next:Option<(i64,Option<String>,Option<String>,Option<i64>)>=sqlx::query_as(
            "UPDATE sis_batches SET workflow_state='importing',progress=0,started_at=$2,updated_at=$2,
            job_ids=CASE WHEN $3=ANY(job_ids) THEN job_ids ELSE array_append(job_ids,$3) END
            WHERE id=(SELECT id FROM sis_batches WHERE account_id=$1 AND workflow_state='created'
              AND NOT EXISTS(SELECT FROM sis_batches WHERE account_id=$1 AND workflow_state IN ('importing','cleanup_batch'))
              ORDER BY created_at,id LIMIT 1 FOR UPDATE) AND workflow_state='created'
            RETURNING id,data,options,attachment_id")
            .bind(account).bind(env.now()).bind(call.job_id).fetch_optional(env.pool).await?;
        let Some((id, raw, options, att)) = next else {
            return Ok(());
        };
        let mut batch = Batch {
            id,
            root: account,
            shard,
            job: call.job_id,
            data: hash(raw.as_deref())?,
            options: hash(options.as_deref())?,
        };
        if batch.data.get("import_type").and_then(V::as_str) != Some("instructure_csv") {
            super::restore::put(
                &mut batch.data,
                "error_message",
                V::Str("Unrecognized import type".into()),
            )?;
            sqlx::query("UPDATE sis_batches SET data=$2,workflow_state='failed',updated_at=$3 WHERE id=$1")
                .bind(id)
                .bind(yaml::encode(&batch.data))
                .bind(env.now())
                .execute(env.pool)
                .await?;
            continue;
        }
        batch
            .process(env, att.ok_or_else(|| JobError::not_found("Attachment"))?)
            .await?;
        if batch.data.get("running_immediately") == Some(&V::Bool(false)) {
            return Ok(());
        }
        if (env.now() - start).num_seconds() > limit {
            return parallel::requeue(env, account, shard).await;
        }
    }
}

#[tokio::test]
#[ignore = "replay import.rb after restoring its seed and input attachment files"]
async fn import_matches_rails_rows_and_files() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use serde_json::Value;
    let output = std::fs::read_to_string(std::env::var("SIS_IMPORT_ORACLE").unwrap()).unwrap();
    let tables: std::collections::BTreeMap<String, String> =
        serde_json::from_str(output.lines().find_map(|s| s.strip_prefix("RESULT=")).unwrap()).unwrap();
    let mut jobs: Vec<(i64, String)> =
        serde_json::from_str(output.lines().find_map(|s| s.strip_prefix("JOBS=")).unwrap()).unwrap();
    let (pool, app) = super::tests::test_app(true).await;
    let env = Env {
        pool: &pool,
        flags: &app.flags,
        local: true,
        now: &|| "2026-12-01T00:00:00".parse().unwrap(),
    };
    for line in output.lines().filter_map(|s| s.strip_prefix("FOLLOWUP=")) {
        jobs.push(serde_json::from_str(line).unwrap());
    }
    let start = chrono::Utc::now().naive_utc();
    for (id, tag) in jobs {
        let row: canvas_jobs::queue::JobRow = sqlx::query_as("SELECT * FROM delayed_jobs WHERE id=$1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(row.tag.as_deref(), Some(tag.as_str()));
        assert_eq!(
            canvas_jobs::worker::perform(&env, row).await.unwrap(),
            canvas_jobs::worker::Outcome::Completed
        );
    }
    for (table, expected) in tables {
        assert!(table.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'));
        let query = format!("SELECT COALESCE(jsonb_agg(t ORDER BY to_jsonb(t)),'[]') FROM {table} t");
        let mut rows: Value = sqlx::query_scalar(&query).fetch_one(&pool).await.unwrap();
        let expected: Value = serde_json::from_str(&expected).unwrap();
        let actual = rows.as_array_mut().unwrap();
        let want = expected.as_array().unwrap();
        assert_eq!(actual.len(), want.len(), "{table}");
        for (row, reference) in actual.iter_mut().zip(want) {
            if table == "sis_batches" && row["updated_at"] != reference["updated_at"] {
                let stamp: chrono::NaiveDateTime = row["updated_at"].as_str().unwrap().parse().unwrap();
                assert!((start..=chrono::Utc::now().naive_utc()).contains(&stamp));
                assert_ne!(reference["updated_at"], "2026-12-01T00:00:00");
                row["updated_at"] = reference["updated_at"].clone();
            }
            let generated: &[&str] = match table.as_str() {
                "users" => &["uuid", "lti_id"],
                "pseudonyms" => &[
                    "password_salt",
                    "crypted_password",
                    "perishable_token",
                    "persistence_token",
                    "single_access_token",
                ],
                _ => &[],
            };
            for &field in generated {
                if row[field] != reference[field] {
                    let got = row[field].as_str().unwrap();
                    let expected = reference[field].as_str().unwrap();
                    assert_eq!(got.len(), expected.len(), "{field}");
                    if field == "crypted_password" {
                        assert_eq!(
                            got.split('$').take(3).collect::<Vec<_>>(),
                            expected.split('$').take(3).collect::<Vec<_>>()
                        );
                    }
                    row[field] = reference[field].clone();
                }
            }
            if matches!(
                table.as_str(),
                "enrollments" | "courses" | "groups" | "group_memberships"
            ) && row["uuid"] != reference["uuid"]
            {
                assert_eq!(row["uuid"].as_str().unwrap().len(), 40);
                row["uuid"] = reference["uuid"].clone();
            }
            if table == "accounts" && row["uuid"] != reference["uuid"] {
                assert_eq!(row["uuid"].as_str().unwrap().len(), 40);
                assert_eq!(row["lti_guid"], format!("{}:canvas-lms", row["uuid"].as_str().unwrap()));
                row["uuid"] = reference["uuid"].clone();
                row["lti_guid"] = reference["lti_guid"].clone();
            }
            if table == "attachments" && row["uuid"] != reference["uuid"] {
                assert_eq!(row["uuid"].as_str().unwrap().len(), 40);
                row["uuid"] = reference["uuid"].clone();
                if row["display_name"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("sis_upload_diffed_"))
                {
                    // Rubyzip and zip-rs use different local headers. Compare
                    // every decompressed entry and verify the stored digest below.
                    assert!(row["filename"].as_str().unwrap().starts_with("sis_csv_diff_generator"));
                    for k in ["filename", "size", "md5"] {
                        row[k] = reference[k].clone();
                    }
                }
                if row["display_name"]
                    .as_str()
                    .is_some_and(|name| name.starts_with("sis_errors_attachment_"))
                {
                    assert!(
                        row["filename"]
                            .as_str()
                            .unwrap()
                            .contains("_processing_warnings_and_errors")
                    );
                    row["filename"] = reference["filename"].clone();
                }
            }
            for (key, v) in reference.as_object().unwrap() {
                assert_eq!(row[key], *v, "{table} {} {key}", row["id"]);
            }
        }
    }
    for line in output.lines().filter_map(|s| s.strip_prefix("FILE=")) {
        let (id, _, data): (i64, String, String) = serde_json::from_str(line).unwrap();
        let (name, actual_path) = files::attachment_path(&env, id).await.unwrap();
        let expected = STANDARD.decode(data).unwrap();
        if name.starts_with("sis_upload_diffed_") {
            let tmp = files::TempDir::new("sis_diff_cmp").unwrap();
            let exp_zip = tmp.path().join("expected.zip");
            std::fs::write(&exp_zip, &expected).unwrap();
            let got: Vec<(String, Vec<u8>)> = files::extract_entries(&name, &actual_path, &tmp.path().join("got"))
                .unwrap()
                .into_iter()
                .map(|e| (e.name, std::fs::read(e.path).unwrap()))
                .collect();
            let want: Vec<(String, Vec<u8>)> = files::extract_entries(&name, &exp_zip, &tmp.path().join("want"))
                .unwrap()
                .into_iter()
                .map(|e| (e.name, std::fs::read(e.path).unwrap()))
                .collect();
            assert_eq!(got, want);
        } else {
            assert_eq!(std::fs::read(&actual_path).unwrap(), expected, "attachment {id}");
        }
    }
}

#[tokio::test]
#[ignore = "replay two_server.rb against isolated login + remote Switchman PostgreSQL servers with FDW"]
async fn two_server_sis_import_matches_rails() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use serde_json::Value;

    let output = std::fs::read_to_string(std::env::var("SIS_TWO_SERVER_ORACLE").unwrap()).unwrap();
    let remote_tables: std::collections::BTreeMap<String, String> = serde_json::from_str(
        output
            .lines()
            .find_map(|s| s.strip_prefix("REMOTE_RESULT="))
            .unwrap(),
    )
    .unwrap();
    let login_tables: std::collections::BTreeMap<String, String> = serde_json::from_str(
        output
            .lines()
            .find_map(|s| s.strip_prefix("LOGIN_RESULT="))
            .unwrap(),
    )
    .unwrap();
    let (login_pool, app) = super::tests::test_app(true).await;
    let remote_url = std::env::var("CANVAS_DATABASE_URL_remote15").unwrap();
    let remote_pool = sqlx::PgPool::connect(&remote_url).await.unwrap();
    let env = Env {
        pool: &login_pool,
        flags: &app.flags,
        local: true,
        now: &|| "2026-12-01T00:00:00".parse().unwrap(),
    };
    let start = chrono::Utc::now().naive_utc();
    // Claim and run the shard-2 SisBatch.process_all_for_account job (priority 20)
    // through the real multi-shard worker claim + perform_on routing.
    assert!(
        canvas_jobs::worker::run_in_pool(
            &env,
            "w28-sis-two-server",
            canvas_jobs::ruby::CANVAS_QUEUE,
            20,
            20,
        )
        .await
        .unwrap(),
        "expected shard-2 SisBatch.process_all_for_account job to be claimed"
    );

    let check_tables = |pool: &sqlx::PgPool,
                        tables: std::collections::BTreeMap<String, String>| {
        let pool = pool.clone();
        async move {
            for (table, expected) in tables {
                assert!(table.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'));
                let query =
                    format!("SELECT COALESCE(jsonb_agg(t ORDER BY to_jsonb(t)),'[]') FROM {table} t");
                let mut rows: Value = sqlx::query_scalar(&query).fetch_one(&pool).await.unwrap();
                let expected: Value = serde_json::from_str(&expected).unwrap();
                let actual = rows.as_array_mut().unwrap();
                let want = expected.as_array().unwrap();
                assert_eq!(actual.len(), want.len(), "{table}");
                for (row, reference) in actual.iter_mut().zip(want) {
                    if table == "sis_batches" && row["updated_at"] != reference["updated_at"] {
                        let stamp: chrono::NaiveDateTime =
                            row["updated_at"].as_str().unwrap().parse().unwrap();
                        assert!((start..=chrono::Utc::now().naive_utc()).contains(&stamp));
                        assert_ne!(reference["updated_at"], "2026-12-01T00:00:00");
                        row["updated_at"] = reference["updated_at"].clone();
                    }
                    let generated: &[&str] = match table.as_str() {
                        "users" => &["uuid", "lti_id"],
                        "pseudonyms" => &[
                            "password_salt",
                            "crypted_password",
                            "perishable_token",
                            "persistence_token",
                            "single_access_token",
                        ],
                        _ => &[],
                    };
                    for &field in generated {
                        if row[field] != reference[field] {
                            let got = row[field].as_str().unwrap();
                            let expected = reference[field].as_str().unwrap();
                            assert_eq!(got.len(), expected.len(), "{field}");
                            row[field] = reference[field].clone();
                        }
                    }
                    if matches!(
                        table.as_str(),
                        "enrollments" | "courses" | "groups" | "group_memberships"
                    ) && row["uuid"] != reference["uuid"]
                    {
                        assert_eq!(row["uuid"].as_str().unwrap().len(), 40);
                        row["uuid"] = reference["uuid"].clone();
                    }
                    if table == "accounts" && row["uuid"] != reference["uuid"] {
                        assert_eq!(row["uuid"].as_str().unwrap().len(), 40);
                        assert_eq!(
                            row["lti_guid"],
                            format!("{}:canvas-lms", row["uuid"].as_str().unwrap())
                        );
                        row["uuid"] = reference["uuid"].clone();
                        row["lti_guid"] = reference["lti_guid"].clone();
                    }
                    if table == "attachments" && row["uuid"] != reference["uuid"] {
                        assert_eq!(row["uuid"].as_str().unwrap().len(), 40);
                        row["uuid"] = reference["uuid"].clone();
                        if row["display_name"]
                            .as_str()
                            .is_some_and(|s| s.starts_with("sis_upload_diffed_"))
                        {
                            assert!(row["filename"].as_str().unwrap().starts_with("sis_csv_diff_generator"));
                            for k in ["filename", "size", "md5"] {
                                row[k] = reference[k].clone();
                            }
                        }
                        if row["display_name"]
                            .as_str()
                            .is_some_and(|name| name.starts_with("sis_errors_attachment_"))
                        {
                            assert!(
                                row["filename"]
                                    .as_str()
                                    .unwrap()
                                    .starts_with("20000000000010_processing_warnings_and_errors")
                            );
                            row["filename"] = reference["filename"].clone();
                        }
                    }
                    for (key, v) in reference.as_object().unwrap() {
                        assert_eq!(row[key], *v, "{table} {} {key}", row["id"]);
                    }
                }
            }
        }
    };

    check_tables(&remote_pool, remote_tables).await;
    check_tables(&login_pool, login_tables).await;

    let remote_env = Env {
        pool: &remote_pool,
        flags: &app.flags,
        local: true,
        now: &|| "2026-12-01T00:00:00".parse().unwrap(),
    };
    for line in output.lines().filter_map(|s| s.strip_prefix("FILE=")) {
        let (id, _, _, data): (i64, String, String, String) = serde_json::from_str(line).unwrap();
        let (name, actual_path) = files::attachment_path(&remote_env, id).await.unwrap();
        let expected = STANDARD.decode(data).unwrap();
        if name.starts_with("sis_upload_diffed_") {
            let tmp = files::TempDir::new("sis_two_srv_diff").unwrap();
            let exp_zip = tmp.path().join("expected.zip");
            std::fs::write(&exp_zip, &expected).unwrap();
            let got: Vec<(String, Vec<u8>)> =
                files::extract_entries(&name, &actual_path, &tmp.path().join("got"))
                    .unwrap()
                    .into_iter()
                    .map(|e| (e.name, std::fs::read(e.path).unwrap()))
                    .collect();
            let want: Vec<(String, Vec<u8>)> =
                files::extract_entries(&name, &exp_zip, &tmp.path().join("want"))
                    .unwrap()
                    .into_iter()
                    .map(|e| (e.name, std::fs::read(e.path).unwrap()))
                    .collect();
            assert_eq!(got, want);
        } else {
            assert_eq!(std::fs::read(&actual_path).unwrap(), expected, "attachment {id}");
        }
    }

    // Verify foreign schema (canvas_fdw_2) read from the login server sees the
    // newly imported shard-2 course with its global Switchman ID.
    let scoped = canvas_db::Shards::from_default_pool(login_pool.clone())
        .including(&[2])
        .await
        .unwrap()
        .expect("canvas_fdw_2 foreign schema should resolve on login server");
    let course: (i64, String, String, String) = sqlx::query_as(
        "SELECT id, name, sis_source_id, workflow_state FROM courses WHERE sis_source_id = 'RC'",
    )
    .fetch_one(scoped.default_pool())
    .await
    .unwrap();
    assert_eq!(
        course,
        (
            20_000_000_000_001,
            "Remote Computing".to_string(),
            "RC".to_string(),
            "claimed".to_string()
        )
    );
}
