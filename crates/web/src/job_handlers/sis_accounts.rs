//! Account and SIS jobs that use web storage, caching or grading.
mod bulk;
mod errors;
mod grades;
mod import;
mod restore;
use super::Call;
use canvas_jobs::queue::{Strand, priority};
use canvas_jobs::ruby::{self, PerformableMethod, RubyJob, RubyOptions, RubyValue as R};
use canvas_jobs::worker::{Env, JobError};

pub(super) const TAGS: &[&str] = &[
    "Account::BulkUpdate#remove_users",
    "Account::BulkUpdate#update_users",
    "Account#recompute_assignments_using_account_default",
    "Account#regrade_affected_assignments",
    "SisBatch#write_errors_to_file",
    "SisBatch.process_all_for_account",
    "SisBatch#process_without_send_later",
    "SisBatch#do_batch_end_work",
    "SIS::CSV::ImportRefactored#run_parallel_importer",
    "SisBatch#restore_states_for_batch",
    "Enrollment::BatchStateUpdater.run_call_backs_for",
    "EnrollmentState.force_recalculation",
    "Account#clear_k5_cache",
    "Account#clear_downstream_caches",
    "Account.invalidate_inherited_caches",
    "Pseudonym#ensure_global_lookup_record",
];

fn keys(args: &[R]) -> Result<Vec<&str>, JobError> {
    args.iter()
        .map(|arg| match arg {
            R::Symbol(key) | R::Str(key) => Ok(key.as_str()),
            _ => Err(JobError::new("Expected cache key")),
        })
        .collect()
}

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    if matches!(
        call.tag.as_str(),
        "SisBatch.process_all_for_account"
            | "SisBatch#process_without_send_later"
            | "SisBatch#do_batch_end_work"
            | "SIS::CSV::ImportRefactored#run_parallel_importer"
    ) {
        return import::parallel::perform(env, call).await;
    }
    if call.tag.starts_with("Account::BulkUpdate#") {
        return bulk::perform(env, call).await;
    }
    let invalid = || JobError::new(format!("Invalid arguments for {}", call.tag));
    if matches!(
        call.tag.as_str(),
        "Account#recompute_assignments_using_account_default" | "Account#regrade_affected_assignments"
    ) {
        return grades::perform(env, call).await;
    }
    if matches!(
        call.tag.as_str(),
        "Enrollment::BatchStateUpdater.run_call_backs_for" | "EnrollmentState.force_recalculation"
    ) {
        return restore::callbacks(env, call).await;
    }
    if call.tag == "SisBatch#restore_states_for_batch" {
        return restore::run(env, call).await;
    }
    if call.tag == "Pseudonym#ensure_global_lookup_record" {
        return import::global_lookups::perform(env, call).await;
    }
    if call.tag == "SisBatch#write_errors_to_file" {
        return errors::write(env, call).await.map(drop);
    }
    let (record, args) = match (call.tag.as_str(), call.args.as_slice()) {
        ("Account.invalidate_inherited_caches", [account, R::Array(args)]) => (account, args.as_slice()),
        ("Account#clear_downstream_caches", args) | ("Account#clear_k5_cache", args @ []) => (&call.receiver, args),
        _ => return Err(invalid()),
    };
    let R::ActiveRecord { class, id } = record else {
        return Err(invalid());
    };
    if class != "Account" {
        return Err(invalid());
    }
    if !sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT FROM accounts WHERE id = $1)")
        .bind(id)
        .fetch_one(env.pool)
        .await?
    {
        return Err(JobError::not_found("Account"));
    }
    let shard = import::active_shard(env, call.shard_id).await?;
    let global = |id: i64| import::global_id(shard, id);
    if call.tag == "Account#clear_k5_cache" {
        if !super::app().test_mode {
            let users: Vec<i64> =
                sqlx::query_scalar("SELECT user_id FROM user_account_associations WHERE account_id = $1")
                    .bind(id)
                    .fetch_all(env.pool)
                    .await?;
            for user in users {
                clear(&format!("{{cache_register/users/{}}}/k5_user", global(user))).await;
            }
        }
        return Ok(());
    }
    let mut ids = canvas_db::sis_jobs_rows::sub_account_ids_recursive(env.pool, *id).await?;
    let keys = keys(args)?;
    if call.tag == "Account#clear_downstream_caches" {
        // The worker reads the primary. There is no secondary connection
        // whose WAL replay position must catch up before invalidation.
        if !super::app().test_mode {
            for account in std::iter::once(id).chain(&ids) {
                for key in &keys {
                    clear(&format!("{{cache_register/accounts/{}}}/{key}", global(*account))).await;
                }
            }
        }
        return Ok(());
    }
    if !super::app().test_mode {
        for account in &ids {
            for key in &keys {
                clear(&format!("rails80:{key}/{}", global(*account))).await;
            }
        }
    }
    let mut states = vec![];
    if keys.contains(&"restrict_student_future_view") {
        states.extend(["pending_invited", "pending_active"]);
    }
    if keys.contains(&"restrict_student_past_view") {
        states.push("completed");
    }
    if !states.is_empty() {
        ids.insert(0, *id);
        invalidate_access(env, ids, states, shard).await?;
    }
    Ok(())
}

async fn clear(key: &str) {
    // CacheRegister ignores connection errors.
    canvas_web_core::throttle::redis(super::app(), &["DEL", key]).await;
}

async fn invalidate_access(env: &Env<'_>, ids: Vec<i64>, states: Vec<&str>, shard: i64) -> Result<(), JobError> {
    let mut after = 0i64;
    loop {
        let batch: Vec<i64> = sqlx::query_scalar(
            "SELECT e.id FROM enrollments e JOIN courses c ON c.id = e.course_id
             WHERE c.account_id = ANY($1) AND e.type IN ('StudentEnrollment','ObserverEnrollment')
               AND e.id > $2 ORDER BY e.id LIMIT 1000",
        )
        .bind(&ids)
        .bind(after)
        .fetch_all(env.pool)
        .await?;
        let Some(&last) = batch.last() else { return Ok(()) };
        after = last;
        let updated = sqlx::query(
            "UPDATE enrollment_states SET lock_version = COALESCE(lock_version,0) + 1, access_is_current = false
             WHERE enrollment_id = ANY($1) AND state = ANY($2)",
        )
        .bind(&batch)
        .bind(&states)
        .execute(env.pool)
        .await?;
        if updated.rows_affected() == 0 {
            continue;
        }
        if env.local {
            let stale: Vec<i64> = sqlx::query_scalar(
                "SELECT enrollment_id FROM enrollment_states WHERE enrollment_id = ANY($1)
                 AND (access_is_current = false OR state_is_current = false) ORDER BY enrollment_id",
            )
            .bind(&batch)
            .fetch_all(env.pool)
            .await?;
            for enrollment in stale {
                canvas_web_core::routes::enrollments::current_state::ensure_current(env.pool, enrollment, env.now())
                    .await
                    .map_err(|error| JobError::new(error.0))?;
            }
        } else {
            let job = RubyJob::PerformableMethod(
                PerformableMethod::on_class("EnrollmentState", "process_account_states_in_ranges")
                    .arg(R::Int(batch[0]))
                    .arg(R::Int(last))
                    .arg(R::Array(ids.iter().copied().map(R::Int).collect())),
            );
            let opts = RubyOptions {
                priority: priority::LOW,
                shard_id: ruby::shard_id_from_default(shard),
                strand: Strand::N(
                    "invalidate_access_for_accounts".into(),
                    ruby::shard_id_from_default(shard).map(|s| s.to_string()),
                ),
                ..Default::default()
            };
            let login = env.login_pool();
            let mut conn = login.acquire().await?;
            ruby::enqueue(&mut conn, &job, &opts, env.now())
                .await
                .map_err(|e| JobError::new(format!("{e:?}")))?;
        }
    }
}

pub(super) async fn on_permanent_failure(env: &Env<'_>, call: &Call, error: &JobError) -> Result<(), sqlx::Error> {
    if call.tag == "SisBatch#restore_states_for_batch" {
        restore::failure(env, call, error).await?;
    } else if matches!(
        call.tag.as_str(),
        "SisBatch.process_all_for_account" | "SIS::CSV::ImportRefactored#run_parallel_importer"
    ) {
        import::parallel::failure(env, call, error)
            .await
            .map_err(|e| sqlx::Error::Protocol(e.message))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use canvas_web_core::throttle::redis;

    pub(super) async fn test_app(test_mode: bool) -> (sqlx::PgPool, crate::AppState) {
        let pool = sqlx::PgPool::connect(&std::env::var("CANVAS_RUST_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
        let name: String = sqlx::query_scalar("SELECT current_database()")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert!(
            name.strip_prefix("canvas_test_")
                .is_some_and(|s| s.parse::<u32>().is_ok())
        );
        let app = std::sync::Arc::new(crate::App {
            db: canvas_db::Shards::from_default_pool(pool.clone()),
            cookie_key: canvas_core::cookie::CookieKey::new(&"a".repeat(64)).unwrap(),
            encryption_keys: crate::EncryptionKeys::new("b".repeat(32), vec![]),
            test_mode,
            upstream: crate::proxy::Upstream::new("http://127.0.0.1:9").unwrap(),
            flags: canvas_flags::Registry::load(
                &[std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../config/feature_flags").as_path()],
                canvas_flags::Environment::Ci,
            ).unwrap(),
        });
        crate::job_handlers::register(app.clone());
        (pool, app)
    }

    #[tokio::test]
    #[ignore = "requires cache.rb output and an isolated Redis instance"]
    async fn account_jobs_clear_descendant_keys_and_recalculate_access() {
        let output = std::fs::read_to_string(std::env::var("SIS_CACHE_ORACLE").unwrap()).unwrap();
        replay(&output).await;
    }

    #[tokio::test]
    #[ignore = "requires grades.rb output in a private slot"]
    async fn grading_jobs_match_rails() {
        let output = std::fs::read_to_string(std::env::var("SIS_GRADES_ORACLE").unwrap()).unwrap();
        replay(&output).await;
    }

    #[tokio::test]
    #[ignore = "requires bulk.rb output in a private slot"]
    async fn bulk_accounts_match_rails() {
        let output = std::fs::read_to_string(std::env::var("SIS_BULK_ORACLE").unwrap()).unwrap();
        replay(&output).await;
    }

    async fn replay(output: &str) {
        let tokens: Option<Vec<i64>> = output
            .lines()
            .find_map(|s| s.strip_prefix("TOKENS="))
            .map(|ids| serde_json::from_str(ids).unwrap());
        let production = output.lines().find_map(|s| s.strip_prefix("PROD="));
        let jobs: Vec<(i64, String)> =
            serde_json::from_str(output.lines().find_map(|s| s.strip_prefix("JOBS=")).unwrap()).unwrap();
        let tables: std::collections::BTreeMap<String, String> =
            serde_json::from_str(output.lines().find_map(|s| s.strip_prefix("RESULT=")).unwrap()).unwrap();
        let keys: Vec<String> = if production.is_some() || tokens.is_some() {
            vec![]
        } else {
            assert_eq!(std::env::var("CANVAS_REDIS_HOST").unwrap(), "127.0.0.1");
            assert_ne!(std::env::var("CANVAS_REDIS_PORT").unwrap(), "6379");
            serde_json::from_str(output.lines().find_map(|s| s.strip_prefix("KEYS=")).unwrap()).unwrap()
        };
        let (pool, app) = test_app(production.is_some() || tokens.is_some()).await;
        let mut rotated = Vec::new();
        for id in tokens.iter().flatten() {
            let token: String = sqlx::query_scalar("SELECT perishable_token FROM pseudonyms WHERE id=$1")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
            rotated.push((*id, token));
        }
        let time = if tokens.is_some() {
            "2026-12-01T00:00:00"
        } else {
            "2026-06-01T00:00:00"
        };
        let env = Env {
            pool: &pool,
            flags: &app.flags,
            local: true,
            now: &|| time.parse().unwrap(),
        };
        for key in &keys {
            redis(&app, &["SET", key, "stale"]).await.unwrap();
        }
        let mut requeue = None;
        for (id, tag) in jobs {
            let row: canvas_jobs::queue::JobRow = sqlx::query_as("SELECT * FROM delayed_jobs WHERE id = $1")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
            assert_eq!(row.tag.as_ref(), Some(&tag));
            let call = Call::parse(id, row.shard_id, &tag, row.handler.as_deref().unwrap()).unwrap();
            let result = canvas_jobs::worker::perform(&env, row).await.unwrap();
            assert_eq!(result, canvas_jobs::worker::Outcome::Completed, "{tag}");
            if call.tag == "Account#recompute_assignments_using_account_default" {
                requeue = Some(call);
            }
        }
        for key in &keys {
            assert_eq!(redis(&app, &["EXISTS", key]).await.unwrap(), ["0"], "{key}");
        }
        for (id, old) in rotated {
            let token: String = sqlx::query_scalar("SELECT perishable_token FROM pseudonyms WHERE id=$1")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
            assert_eq!(token.len(), 20);
            assert_ne!(old, token);
        }
        for (table, expected) in tables {
            assert!(table.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'));
            let key = if table == "enrollment_states" {
                "enrollment_id"
            } else {
                "id"
            };
            let fields = match table.as_str() {
                "auditor_pseudonym_records" => "to_jsonb(t) - 'id' - 'hostname' - 'pid' - 'uuid'",
                "pseudonyms" => "to_jsonb(t) - 'perishable_token'",
                _ => "t",
            };
            let query = format!("SELECT COALESCE(jsonb_agg({fields} ORDER BY {key}),'[]')::text FROM public.{table} t");
            let actual: String = sqlx::query_scalar(&query).fetch_one(&pool).await.unwrap();
            assert_eq!(actual, expected, "{table}");
        }
        if let Some(expected) = production {
            let last: i64 = sqlx::query_scalar("SELECT COALESCE(max(id),0) FROM delayed_jobs")
                .fetch_one(&pool)
                .await
                .unwrap();
            requeue.unwrap().perform(&Env { local: false, ..env }).await.unwrap();
            let actual: String = sqlx::query_scalar(
                "SELECT jsonb_agg(to_jsonb(t) - 'id' ORDER BY id)::text FROM delayed_jobs t WHERE id > $1",
            )
            .bind(last)
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(actual, expected);
        }
    }
    #[tokio::test]
    #[ignore = "requires errors.rb output in a private slot"]
    async fn sis_csv_matches_rails() {
        let output = std::fs::read_to_string(std::env::var("SIS_ERRORS_ORACLE").unwrap()).unwrap();
        let value = |prefix: &str| output.lines().find_map(|line| line.strip_prefix(prefix)).unwrap();
        let (id, tag, batch): (i64, String, i64) = serde_json::from_str(value("JOB=")).unwrap();
        let (pool, app) = test_app(false).await;
        let row: canvas_jobs::queue::JobRow = sqlx::query_as("SELECT * FROM delayed_jobs WHERE id = $1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
        let call = Call::parse(id, row.shard_id, &tag, row.handler.as_deref().unwrap()).unwrap();
        let store = canvas_web_core::file_store::LocalStore::from_env(app.test_mode).unwrap();
        for local in [true, false] {
            let env = Env {
                pool: &pool,
                flags: &app.flags,
                local,
                now: &|| "2026-06-01T00:00:00".parse().unwrap(),
            };
            call.perform(&env).await.unwrap();
            let (file_id, name, meta): (i64, String, String) = sqlx::query_as(
                "SELECT id, filename, (to_jsonb(a) - 'id' - 'filename' - 'uuid')::text
                 FROM attachments a WHERE context_type='SisBatch' AND context_id=$1 ORDER BY id DESC LIMIT 1",
            )
            .bind(batch)
            .fetch_one(&pool)
            .await
            .unwrap();
            let bytes = store.read(file_id, &name).unwrap();
            std::fs::remove_file(store.full_filename(file_id, &name)).unwrap();
            assert_eq!(bytes, serde_json::from_str::<String>(value("CSV=")).unwrap().as_bytes());
            assert_eq!(meta, value("META="));
            assert_eq!(name.rsplitn(3, '-').last(), value("FILE=").rsplitn(3, '-').last());
            let linked: Option<i64> = sqlx::query_scalar("SELECT errors_attachment_id FROM sis_batches WHERE id = $1")
                .bind(batch)
                .fetch_one(&pool)
                .await
                .unwrap();
            assert_eq!(linked, (!local).then_some(file_id));
        }
        canvas_jobs::queue::destroy(&pool, id).await.unwrap();
        let queue: String =
            sqlx::query_scalar("SELECT COALESCE(jsonb_agg(j ORDER BY id),'[]')::text FROM delayed_jobs j")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(queue, value("QUEUE="));
    }

    #[tokio::test]
    #[ignore = "requires SIS_RESTORE_ORACLE from rust/scripts/w28-jobs-sis-import/restore.rb"]
    async fn restore_filters_preserve_unselected_changes_until_full_restore() {
        let output = std::fs::read_to_string(std::env::var("SIS_RESTORE_ORACLE").unwrap()).unwrap();
        let jobs: Vec<(i64, String)> =
            serde_json::from_str(output.lines().find_map(|s| s.strip_prefix("JOBS=")).unwrap()).unwrap();
        let tables: std::collections::BTreeMap<String, String> =
            serde_json::from_str(output.lines().find_map(|s| s.strip_prefix("RESULT=")).unwrap()).unwrap();
        let (pool, app) = test_app(true).await;
        let env = Env {
            pool: &pool,
            flags: &app.flags,
            local: true,
            now: &|| "2026-06-01T00:00:00".parse().unwrap(),
        };
        let mut states = output.lines().filter_map(|s| s.strip_prefix("STATE="));
        let start: chrono::NaiveDateTime = sqlx::query_scalar("SELECT clock_timestamp() AT TIME ZONE 'UTC'")
            .fetch_one(&pool)
            .await
            .unwrap();
        for (id, tag) in jobs {
            let row: canvas_jobs::queue::JobRow = sqlx::query_as("SELECT * FROM delayed_jobs WHERE id = $1")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
            let call = Call::parse(id, row.shard_id, &tag, row.handler.as_deref().unwrap()).unwrap();
            let batch = bulk::record(Some(&call.receiver), "SisBatch").unwrap();
            assert_eq!(
                canvas_jobs::worker::perform(&env, row).await.unwrap(),
                canvas_jobs::worker::Outcome::Completed
            );
            let actual: serde_json::Value = sqlx::query_scalar(
                "SELECT jsonb_build_array(workflow_state, job_ids, ARRAY(SELECT id FROM sis_batch_roll_back_data
                 WHERE sis_batch_id=$1 AND workflow_state='restored' ORDER BY id)) FROM sis_batches WHERE id=$1",
            )
            .bind(batch)
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(
                actual,
                serde_json::from_str::<serde_json::Value>(states.next().unwrap()).unwrap()
            );
        }
        for (table, expected) in tables {
            assert!(table.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'));
            let key = if table == "enrollment_states" {
                "enrollment_id"
            } else {
                "id"
            };
            let query = format!("SELECT COALESCE(jsonb_agg(t ORDER BY {key}),'[]') FROM public.{table} t");
            let mut actual: serde_json::Value = sqlx::query_scalar(&query).fetch_one(&pool).await.unwrap();
            let expected: serde_json::Value = serde_json::from_str(&expected).unwrap();
            if matches!(table.as_str(), "accounts" | "courses" | "enrollment_terms") {
                // restore_sql uses database NOW(), independent of Timecop.
                for (row, want) in actual
                    .as_array_mut()
                    .unwrap()
                    .iter_mut()
                    .zip(expected.as_array().unwrap())
                {
                    if row["updated_at"] != want["updated_at"] {
                        let stamp: chrono::NaiveDateTime = row["updated_at"].as_str().unwrap().parse().unwrap();
                        assert!((start..=chrono::Utc::now().naive_utc()).contains(&stamp));
                        row["updated_at"] = want["updated_at"].clone();
                    }
                }
            }
            assert_eq!(actual, expected, "{table}");
        }
    }
}
