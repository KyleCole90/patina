//! SisBatch#restore_states_for_batch. Only these model names may select a table.
use super::bulk::record;
use super::{Call, Env, JobError, PerformableMethod, R, RubyJob, RubyOptions, Strand, ruby};
use canvas_core::yaml::{self, Value as V};
use sqlx::PgConnection;

const ORDER: &[(&str, &str)] = &[
    ("Account", "accounts"),
    ("EnrollmentTerm", "enrollment_terms"),
    ("AbstractCourse", "abstract_courses"),
    ("Course", "courses"),
    ("CourseSection", "course_sections"),
    ("GroupCategory", "group_categories"),
    ("Group", "groups"),
    ("Pseudonym", "pseudonyms"),
    ("CommunicationChannel", "communication_channels"),
    ("Enrollment", "enrollments"),
    ("GroupMembership", "group_memberships"),
    ("InstitutionalTagCategory", "institutional_tag_categories"),
    ("InstitutionalTag", "institutional_tags"),
    (
        "InstitutionalTagAssociation",
        "institutional_tag_associations",
    ),
    ("UserObserver", "user_observers"),
    ("AccountUser", "account_users"),
    ("AssignmentOverrideStudent", "assignment_override_students"),
];

pub(super) fn put(hash: &mut V, key: &str, value: V) -> Result<(), JobError> {
    let V::Hash(pairs) = hash else {
        return Err(JobError::new("Expected SIS data hash"));
    };
    let symbol = V::Symbol(key.into());
    if let Some((_, old)) = pairs.iter_mut().find(|(k, _)| *k == symbol) {
        *old = value;
    } else {
        pairs.push((symbol, value));
    }
    Ok(())
}

pub(super) async fn statistics(
    conn: &mut PgConnection,
    batch: i64,
    data: &mut V,
    restore: bool,
) -> Result<(), JobError> {
    let changes: Vec<(String, String, String, i64, i64)> = sqlx::query_as(
        "SELECT context_type, previous_workflow_state, updated_workflow_state,
          count(*), count(*) FILTER (WHERE workflow_state='restored')
         FROM sis_batch_roll_back_data WHERE sis_batch_id=$1 GROUP BY 1,2,3",
    )
    .bind(batch)
    .fetch_all(conn)
    .await?;
    let existing = restore.then(|| data.get("statistics")).flatten();
    let mut stats = existing.cloned().unwrap_or(V::Hash(vec![]));
    if existing.is_none() {
        put(
            &mut stats,
            "total_state_changes",
            V::Int(changes.iter().map(|c| c.3).sum()),
        )?;
    }
    for &(kind, _) in ORDER {
        let mut counters = stats.get(kind).cloned().unwrap_or(V::Hash(vec![]));
        let (mut created, mut restored, mut concluded, mut deactivated, mut deleted) =
            (0, 0, 0, 0, 0);
        for (_, before, after, n, rolled_back) in changes.iter().filter(|c| c.0 == kind) {
            let active = match kind {
                "Course" => matches!(after.as_str(), "claimed" | "created" | "available"),
                "Group" => after == "available",
                "GroupMembership" => after == "accepted",
                _ => after == "active",
            };
            if active && matches!(before.as_str(), "non-existent" | "creation_pending") {
                created += n;
            }
            if restore {
                restored += rolled_back;
            } else if active
                && match kind {
                    "CommunicationChannel" => matches!(before.as_str(), "retired" | "unconfirmed"),
                    "Course" => matches!(before.as_str(), "completed" | "deleted"),
                    "Enrollment" => matches!(
                        before.as_str(),
                        "inactive" | "completed" | "rejected" | "deleted"
                    ),
                    _ => before == "deleted",
                }
            {
                restored += n;
            }
            if after == "completed" {
                concluded += n;
            }
            if after == "inactive" {
                deactivated += n;
            }
            if after
                == if kind == "CommunicationChannel" {
                    "retired"
                } else {
                    "deleted"
                }
            {
                deleted += n;
            }
        }
        if existing.is_none() {
            put(&mut counters, "created", V::Int(created))?;
        }
        put(&mut counters, "restored", V::Int(restored))?;
        if existing.is_none() {
            if matches!(kind, "Course" | "Enrollment") {
                put(&mut counters, "concluded", V::Int(concluded))?;
            }
            if kind == "Enrollment" {
                put(&mut counters, "deactivated", V::Int(deactivated))?;
            }
            put(&mut counters, "deleted", V::Int(deleted))?;
        }
        put(&mut stats, kind, counters)?;
    }
    put(data, "statistics", stats)
}

async fn finalize_enrollments(
    conn: &mut PgConnection,
    call: &Call,
    account: i64,
    ids: &[i64],
    now: chrono::NaiveDateTime,
) -> Result<(), JobError> {
    for slice in ids.chunks(1000) {
        let job =
            PerformableMethod::on_class("Enrollment::BatchStateUpdater", "run_call_backs_for")
                .arg(R::Array(slice.iter().copied().map(R::Int).collect()))
                .kwarg(
                    "root_account",
                    R::ActiveRecord {
                        class: "Account".into(),
                        id: account,
                    },
                );
        let opts = RubyOptions {
            strand: Strand::N(
                "restore_states_batch_updater".into(),
                Some(account.to_string()),
            ),
            shard_id: call.shard_id,
            ..Default::default()
        };
        ruby::enqueue(conn, &RubyJob::PerformableMethod(job), &opts, now)
            .await
            .map_err(|e| JobError::new(format!("{e:?}")))?;
        let students: Vec<(i64,i64,i64)> = sqlx::query_as(
            "SELECT course_id,user_id,id FROM enrollments WHERE id=ANY($1) AND type='StudentEnrollment' ORDER BY id")
            .bind(slice).fetch_all(&mut *conn).await?;
        for (course, user, enrollment) in students {
            canvas_db::enrollments_store::restore_submissions_and_scores(
                conn, course, user, enrollment,
            )
            .await?;
        }
    }
    Ok(())
}

async fn update_contexts(
    conn: &mut PgConnection,
    table: &str,
    rows: &[i64],
    now: chrono::NaiveDateTime,
) -> Result<Vec<i64>, sqlx::Error> {
    if table == "group_categories" {
        sqlx::query("UPDATE group_categories t SET deleted_at=CASE WHEN r.previous_workflow_state='active' THEN NULL ELSE $2 END,
                     updated_at=$2 FROM sis_batch_roll_back_data r WHERE r.id=ANY($1) AND t.id=r.context_id")
            .bind(rows).bind(now).execute(conn).await?;
        return Ok(vec![]);
    }
    let missing = if table == "communication_channels" {
        "retired"
    } else {
        "deleted"
    };
    sqlx::query_scalar(&format!(
        "UPDATE {table} t SET workflow_state=x.state,updated_at=NOW()
         FROM (SELECT context_id, CASE WHEN previous_workflow_state='non-existent' THEN $2
                    ELSE previous_workflow_state END AS state FROM sis_batch_roll_back_data WHERE id=ANY($1)) x
         WHERE t.id=x.context_id AND t.workflow_state IS DISTINCT FROM x.state RETURNING t.id"))
        .bind(rows).bind(missing).fetch_all(conn).await
}

async fn restore_slice(
    conn: &mut PgConnection,
    table: &str,
    rows: &[i64],
    now: chrono::NaiveDateTime,
) -> Result<Vec<i64>, sqlx::Error> {
    use sqlx::Connection;
    let mut savepoint = conn.begin().await?;
    match update_contexts(&mut savepoint, table, rows, now).await {
        Ok(ids) => {
            savepoint.commit().await?;
            return Ok(ids);
        }
        Err(e)
            if e.as_database_error()
                .is_some_and(|e| e.is_unique_violation()) =>
        {
            savepoint.rollback().await?
        }
        Err(e) => return Err(e),
    }
    // A duplicate key in one context must not prevent the other restores.
    let mut changed = Vec::new();
    for id in rows {
        let mut attempt = conn.begin().await?;
        match update_contexts(&mut attempt, table, &[*id], now).await {
            Ok(ids) => {
                attempt.commit().await?;
                changed.extend(ids);
            }
            Err(e)
                if e.as_database_error()
                    .is_some_and(|e| e.is_unique_violation()) =>
            {
                attempt.rollback().await?;
                sqlx::query("INSERT INTO sis_batch_errors (sis_batch_id,root_account_id,message,failure,created_at)
                    SELECT r.sis_batch_id,b.account_id,'Couldn''t rollback SIS batch data for row - ' || r.id,false,$2
                    FROM sis_batch_roll_back_data r JOIN sis_batches b ON b.id=r.sis_batch_id WHERE r.id=$1")
                    .bind(id).bind(now).execute(&mut *conn).await?;
                sqlx::query("UPDATE sis_batch_roll_back_data SET workflow_state='failed',updated_at=$2 WHERE id=$1")
                    .bind(id).bind(now).execute(&mut *conn).await?;
            }
            Err(e) => return Err(e),
        }
    }
    Ok(changed)
}

pub(super) async fn run(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let batch = record(Some(&call.receiver), "SisBatch")?;
    let progress = call
        .args
        .first()
        .filter(|r| !matches!(r, R::Nil))
        .map(|r| record(Some(r), "Progress"))
        .transpose()?;
    let enabled = |key| matches!(call.keyword(key), Some(R::Bool(true)));
    let (undelete, unconclude, mode) = (
        enabled("undelete_only"),
        enabled("unconclude_only"),
        enabled("batch_mode"),
    );
    let (account, raw): (i64, Option<String>) = sqlx::query_as(
        "UPDATE sis_batches SET workflow_state='restoring', updated_at=$2,
         job_ids=CASE WHEN $3=ANY(job_ids) THEN job_ids ELSE array_append(job_ids,$3) END
         WHERE id=$1 RETURNING account_id,data",
    )
    .bind(batch)
    .bind(env.now())
    .bind(call.job_id)
    .fetch_optional(env.pool)
    .await?
    .ok_or_else(|| JobError::not_found("SisBatch"))?;
    let mut data = raw
        .map(|s| yaml::decode(&s))
        .transpose()
        .map_err(|e| JobError::new(e.to_string()))?
        .unwrap_or(V::Hash(vec![]));
    let selected: Vec<(String,i64)> = sqlx::query_as(
        "SELECT context_type,id FROM sis_batch_roll_back_data WHERE sis_batch_id=$1 AND workflow_state='active'
          AND (NOT $2 OR updated_workflow_state IN ('retired','deleted'))
          AND (NOT $3 OR updated_workflow_state='completed') AND (NOT $4 OR batch_mode_delete)
          ORDER BY id")
        .bind(batch).bind(undelete).bind(unconclude).bind(mode).fetch_all(env.pool).await?;
    let mut completed = 0;
    for &(kind, table) in ORDER {
        let ids: Vec<_> = selected
            .iter()
            .filter(|row| row.0 == kind)
            .map(|row| row.1)
            .collect();
        for slice in ids.chunks(if kind == "GroupCategory" { 1000 } else { 5000 }) {
            let mut tx = env.pool.begin().await?;
            let active: Vec<i64> = sqlx::query_scalar(
                "SELECT id FROM sis_batch_roll_back_data
                 WHERE id=ANY($1) AND workflow_state='active' ORDER BY id FOR UPDATE",
            )
            .bind(slice)
            .fetch_all(&mut *tx)
            .await?;
            let mut pending = active.clone();
            if kind == "Enrollment" {
                let deleted: Vec<(i64, i64)> = sqlx::query_as(
                    "SELECT id, context_id FROM sis_batch_roll_back_data
                    WHERE id=ANY($1) AND previous_workflow_state='deleted' ORDER BY id",
                )
                .bind(&active)
                .fetch_all(&mut *tx)
                .await?;
                for chunk in deleted.chunks(1000) {
                    let ids: Vec<_> = chunk.iter().map(|row| row.1).collect();
                    let shard = super::import::active_shard(env, call.shard_id).await?;
                    super::super::courses::sections::destroy_batch(env, shard, &ids).await?;
                }
                pending.retain(|id| deleted.binary_search_by_key(id, |r| r.0).is_err());
            }
            let changed = restore_slice(&mut tx, table, &pending, env.now()).await?;
            if kind == "AssignmentOverrideStudent" {
                sqlx::query("UPDATE assignment_overrides SET workflow_state='active',updated_at=$2
                    WHERE workflow_state='deleted' AND id IN (SELECT assignment_override_id FROM assignment_override_students WHERE id=ANY($1))")
                    .bind(&changed).bind(env.now()).execute(&mut *tx).await?;
            }
            if kind == "Enrollment" {
                finalize_enrollments(&mut tx, call, account, &changed, env.now()).await?;
            }
            completed += sqlx::query(
                "UPDATE sis_batch_roll_back_data SET workflow_state='restored',updated_at=$2
                  WHERE id=ANY($1) AND workflow_state='active'",
            )
            .bind(&active)
            .bind(env.now())
            .execute(&mut *tx)
            .await?
            .rows_affected();
            if let Some(id) = progress {
                sqlx::query("UPDATE progresses SET completion=$2, updated_at=$3 WHERE id=$1")
                    .bind(id)
                    .bind(100.0 * completed as f64 / selected.len() as f64)
                    .bind(env.now())
                    .execute(&mut *tx)
                    .await?;
            }
            tx.commit().await?;
        }
    }
    let mut conn = env.pool.acquire().await?;
    statistics(&mut conn, batch, &mut data, true).await?;
    let state = if undelete || unconclude || mode {
        "partially_restored"
    } else {
        "restored"
    };
    sqlx::query("UPDATE sis_batches SET workflow_state=$2,data=$3,updated_at=$4 WHERE id=$1")
        .bind(batch)
        .bind(state)
        .bind(yaml::encode(&data))
        .bind(env.now())
        .execute(&mut *conn)
        .await?;
    Ok(())
}

pub(super) async fn failure(
    env: &Env<'_>,
    call: &Call,
    error: &JobError,
) -> Result<(), sqlx::Error> {
    let Ok(id) = record(Some(&call.receiver), "SisBatch") else {
        return Ok(());
    };
    let mut tx = env.pool.begin().await?;
    let raw: Option<String> =
        sqlx::query_scalar("SELECT data FROM sis_batches WHERE id=$1 FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?
            .flatten();
    let mut data = raw
        .as_deref()
        .map(yaml::decode)
        .transpose()
        .map_err(|e| sqlx::Error::Decode(Box::new(e)))?
        .unwrap_or(V::Hash(vec![]));
    for (key, value) in [
        ("error_message", error.message.clone()),
        ("stack_trace", format!("{}\n", error.message)),
    ] {
        put(&mut data, key, V::Str(value)).map_err(|e| sqlx::Error::Protocol(e.message))?;
    }
    sqlx::query("UPDATE sis_batches SET workflow_state=CASE WHEN workflow_state IN ('restoring','restored','partially_restored','restore_failed')
        THEN 'restore_failed' ELSE 'failed' END, data=$2,updated_at=$3 WHERE id=$1")
        .bind(id).bind(yaml::encode(&data)).bind(env.now()).execute(&mut *tx).await?;
    tx.commit().await
}

pub(super) async fn callbacks(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let [R::Array(values)] = call.args.as_slice() else {
        return Err(JobError::new("Expected enrollment IDs"));
    };
    let ids: Vec<_> = values
        .iter()
        .map(|v| match v {
            R::Int(id) => Ok(*id),
            _ => Err(JobError::new("Invalid enrollment ID")),
        })
        .collect::<Result<_, _>>()?;
    let force = call.tag == "EnrollmentState.force_recalculation";
    if !force && ids.len() > 1000 {
        return Err(JobError::new("Cannot call with more than 1000 enrollments"));
    }
    if ids.is_empty() {
        return Ok(());
    }
    let shard = super::import::active_shard(env, call.shard_id).await?;
    if force || env.local {
        sqlx::query("UPDATE enrollment_states SET lock_version=coalesce(lock_version,0)+1,state_is_current=false WHERE enrollment_id=ANY($1)")
            .bind(&ids).execute(env.pool).await?;
    }
    if env.local {
        super::super::courses::process_states_for_ids(env, &ids).await?;
    } else {
        let login = env.login_pool();
        let mut opts = RubyOptions {
            shard_id: ruby::shard_id_from_default(shard),
            ..Default::default()
        };
        let method = if force {
            "process_states_for_ids"
        } else {
            let root = record(call.keyword("root_account"), "Account")?;
            let strand = match call.keyword("n_strand_root") {
                Some(R::Str(s)) => s.as_str(),
                _ => "restore_states_enrollment_states",
            };
            let minutes =
                canvas_db::settings::get(&login, "wait_time_to_calculate_enrollment_state")
                    .await?
                    .map_or(1.0, |v| v.parse::<f64>().unwrap_or_default());
            opts.run_at =
                Some(env.now() + chrono::TimeDelta::milliseconds((minutes * 60000.0) as i64));
            opts.max_attempts = 2;
            opts.strand = Strand::N(strand.into(), Some(super::import::global_id(shard, root).to_string()));
            "force_recalculation"
        };
        let job = RubyJob::PerformableMethod(
            PerformableMethod::on_class("EnrollmentState", method).arg(R::Array(values.clone())),
        );
        let mut conn = login.acquire().await?;
        ruby::enqueue(&mut conn, &job, &opts, env.now())
            .await
            .map_err(|e| JobError::new(format!("{e:?}")))?;
    }
    if !force {
        super::super::courses::sections::restore_callbacks(env, shard, &ids).await?;
    }
    Ok(())
}
