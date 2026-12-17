use super::*;
use canvas_db::enrollments_store as store;
use canvas_web_core::{routes::calendar::tz::CalTz, time_parse};

pub(super) async fn grade(env: &Env<'_>, row: &Row<'_>) -> Result<bool, JobError> {
    let id = row.get("enrollment_id");
    let status = row.get("grade_publishing_status");
    if id.is_empty() {
        return row.warning(env, "No enrollment_id given").await;
    }
    if status.is_empty() {
        return row
            .warning(env, format!("No grade_publishing_status given for enrollment {id}"))
            .await;
    }
    let state = status.to_lowercase();
    if !matches!(state.as_str(), "published" | "error") {
        return row
            .warning(
                env,
                format!("Improper grade_publishing_status \"{status}\" for enrollment {id}"),
            )
            .await;
    }
    let changed = sqlx::query(
        "UPDATE enrollments SET grade_publishing_status=$3,grade_publishing_message=$4,updated_at=$5
        WHERE id=$1 AND root_account_id=$2",
    )
    .bind(id.parse::<i64>().ok())
    .bind(row.root)
    .bind(state)
    .bind(row.get("message"))
    .bind(env.now())
    .execute(env.pool)
    .await?;
    if changed.rows_affected() != 1 {
        return row.warning(env, format!("Enrollment {id} doesn't exist")).await;
    }
    Ok(true)
}

pub(super) async fn term(env: &Env<'_>, row: &Row<'_>) -> Result<bool, JobError> {
    let id = row.get("term_id");
    let status = row.get("status");
    let mut dates = [None, None];
    for (i, key) in ["start_date", "end_date"].iter().enumerate() {
        if let Some(raw) = row.optional(key) {
            match time_parse::zone_parse(&CalTz::utc(), raw, env.now()) {
                Ok(v) => dates[i] = v,
                Err(_) => {
                    row.warning(env, format!("Bad date format for term {id}")).await?;
                    break;
                }
            }
        }
    }
    if id.is_empty() {
        return row.warning(env, "No term_id given for a term").await;
    }
    let state = if status.to_lowercase().starts_with("active") {
        "active"
    } else if status.to_lowercase().starts_with("deleted") {
        "deleted"
    } else {
        return row
            .warning(env, format!("Improper status \"{status}\" for term {id}"))
            .await;
    };
    if state == "deleted" && row.enabled("skip_deletes") {
        return Ok(false);
    }
    let old = store::term_by_sis(env.pool, row.root, id).await?;
    let now = env.now();
    let mut tx = env.pool.begin().await?;
    if let Some(role) = row.optional("date_override_enrollment_type") {
        let Some(term) = old else {
            return row.warning(env, "Cannot set date override on non-existent term").await;
        };
        if !matches!(
            role,
            "StudentEnrollment" | "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment"
        ) {
            return row.warning(env, "Invalid date_override_enrollment_type").await;
        }
        let current = store::term_overrides(env.pool, &[term.id])
            .await?
            .into_iter()
            .find(|o| o.enrollment_type.as_deref() == Some(role));
        let stuck = current.as_ref().and_then(|v| v.stuck_sis_fields.as_deref());
        if row.enabled("override_sis_stickiness")
            || !stuck
                .unwrap_or_default()
                .split(',')
                .any(|s| matches!(s, "start_at" | "end_at"))
        {
            if state == "deleted" {
                sqlx::query(
                    "DELETE FROM enrollment_dates_overrides WHERE enrollment_term_id=$1 AND enrollment_type=$2",
                )
                .bind(term.id)
                .bind(role)
                .execute(&mut *tx)
                .await?;
            } else {
                let saved =
                    store::upsert_term_override(&mut tx, term.id, row.root, row.root, role, dates[0], dates[1], now)
                        .await?;
                if !row.enabled("add_sis_stickiness") {
                    sqlx::query("UPDATE enrollment_dates_overrides SET stuck_sis_fields=$2 WHERE id=$1")
                        .bind(saved.id)
                        .bind(stuck)
                        .execute(&mut *tx)
                        .await?;
                }
            }
        }
        sqlx::query("UPDATE enrollment_terms SET sis_batch_id=$2,updated_at=$3 WHERE id=$1")
            .bind(term.id)
            .bind(row.batch)
            .bind(now)
            .execute(&mut *tx)
            .await?;
    } else {
        let Some(mut name) = row.optional("name") else {
            return row.warning(env, format!("No name given for term {id}")).await;
        };
        let term = if let Some(term) = &old {
            let stuck = |key| {
                !row.enabled("override_sis_stickiness")
                    && term
                        .stuck_sis_fields
                        .as_deref()
                        .unwrap_or_default()
                        .split(',')
                        .any(|s| s == key)
            };
            if stuck("name") {
                name = term.name.as_deref().unwrap_or_default();
            }
            if stuck("start_at") || stuck("end_at") {
                dates = [term.start_at, term.end_at];
            }
            store::update_term(&mut tx, term.id, Some(name), Some(id), dates[0], dates[1], now).await?
        } else {
            store::insert_term(&mut tx, row.root, Some(name), Some(id), dates[0], dates[1], now).await?
        };
        let fields = if row.enabled("clear_sis_stickiness") {
            None
        } else if row.enabled("add_sis_stickiness") {
            term.stuck_sis_fields.as_deref()
        } else {
            old.as_ref().and_then(|t| t.stuck_sis_fields.as_deref())
        };
        sqlx::query(
            "UPDATE enrollment_terms SET sis_batch_id=$2,workflow_state=$3,integration_id=coalesce($4,integration_id),
            stuck_sis_fields=$5 WHERE id=$1",
        )
        .bind(term.id)
        .bind(row.batch)
        .bind(state)
        .bind(row.optional("integration_id"))
        .bind(fields)
        .execute(&mut *tx)
        .await?;
        row.change(
            &mut tx,
            "EnrollmentTerm",
            term.id,
            old.as_ref().map(|t| t.workflow_state.as_str()),
            state,
            now,
        )
        .await?;
    }
    tx.commit().await?;
    Ok(true)
}

pub(super) async fn account(env: &Env<'_>, row: &Row<'_>) -> Result<bool, JobError> {
    let key = row.get("account_id");
    if key.is_empty() {
        return row.warning(env, "No account_id given for an account").await;
    }
    let status = row.get("status");
    let deleting = status.to_lowercase().contains("deleted");
    if deleting && row.enabled("skip_deletes") {
        return Ok(false);
    }
    let parent = if let Some(parent) = row.optional("parent_account_id") {
        let found: Option<(i64, String)> =
            sqlx::query_as("SELECT id,workflow_state FROM accounts WHERE root_account_id=$1 AND sis_source_id=$2")
                .bind(row.root)
                .bind(parent)
                .fetch_optional(env.pool)
                .await?;
        let Some((id, state)) = found else {
            return row.warning(env, format!("Parent account didn't exist for {key}")).await;
        };
        if state == "deleted" {
            return row.warning(env,format!("Cannot restore sub_account with ID: {key} because parent_account with ID: {parent} has been deleted.")).await;
        }
        id
    } else {
        row.root
    };
    let old:Option<(i64,String,Option<String>,i64,Option<String>)>=sqlx::query_as(
        "SELECT id,workflow_state,name,parent_account_id,stuck_sis_fields FROM accounts WHERE root_account_id=$1 AND sis_source_id=$2")
        .bind(row.root).bind(key).fetch_optional(env.pool).await?;
    let now = env.now();
    let (id, previous, name, parent, fields, rebuild) = if let Some((id, state, name, old_parent, fields)) = old {
        let stuck = |key| {
            !row.enabled("override_sis_stickiness")
                && fields.as_deref().unwrap_or_default().split(',').any(|s| s == key)
        };
        let new_name = if stuck("name") { None } else { row.optional("name") }
            .map(str::to_owned)
            .or(name);
        let parent = if stuck("parent_account_id") && !row.enabled("add_sis_stickiness") {
            old_parent
        } else {
            parent
        };
        if deleting {
            let (children, courses): (bool, bool) = sqlx::query_as(
                "SELECT EXISTS(SELECT FROM accounts WHERE parent_account_id=$1 AND workflow_state='active'),
              EXISTS(SELECT FROM courses WHERE account_id=$1 AND workflow_state<>'deleted')",
            )
            .bind(id)
            .fetch_one(env.pool)
            .await?;
            if children || courses {
                let what = if children { "sub accounts" } else { "courses" };
                return row
                    .warning(
                        env,
                        format!("Cannot delete the sub_account with ID: {key} because it has active {what}."),
                    )
                    .await;
            }
        }
        (id, Some(state), new_name, parent, fields, parent != old_parent)
    } else {
        let Some(name) = row.optional("name") else {
            return row
                .warning(env, format!("No name given for account {key}, skipping"))
                .await;
        };
        if !status.to_lowercase().starts_with("active") && !status.to_lowercase().starts_with("deleted") {
            return row
                .warning(env, format!("Improper status \"{status}\" for account {key}, skipping"))
                .await;
        }
        let id = canvas_db::accounts_rows::create_sub_account(
            env.pool,
            name,
            parent,
            row.root,
            Some(key),
            None,
            None,
            None,
            &file_store::generate_uuid(),
            now,
        )
        .await?;
        (id, None, Some(name.to_string()), parent, None, true)
    };
    let fields = if row.enabled("clear_sis_stickiness") {
        None
    } else if row.enabled("add_sis_stickiness") {
        Some("name,parent_account_id")
    } else {
        fields.as_deref()
    };
    let state = if deleting {
        "deleted"
    } else if status.to_lowercase().contains("active") {
        "active"
    } else {
        previous.as_deref().unwrap_or("active")
    };
    let mut tx = env.pool.begin().await?;
    sqlx::query("UPDATE accounts SET sis_batch_id=$2,name=$3,parent_account_id=$4,integration_id=coalesce($5,integration_id),
        workflow_state=$6,stuck_sis_fields=$7,updated_at=CASE WHEN (name,parent_account_id,workflow_state,stuck_sis_fields,integration_id)
        IS DISTINCT FROM ($3,$4,$6,$7,coalesce($5,integration_id)) THEN $8 ELSE updated_at END WHERE id=$1")
        .bind(id).bind(row.batch).bind(name).bind(parent).bind(row.optional("integration_id")).bind(state).bind(fields).bind(now).execute(&mut *tx).await?;
    row.change(&mut tx, "Account", id, previous.as_deref(), state, now)
        .await?;
    tx.commit().await?;
    if previous.is_none() {
        let shard = active_shard(env, row.shard).await?;
        let ctrl = env.login_pool();
        canvas_web_core::routes::accounts::invalidate_inherited_caches_on_create(&ctrl, global_id(shard, id), now)
            .await
            .map_err(|e| JobError::new(e.0))?;
    }
    if rebuild {
        for method in [
            PerformableMethod::on_record("Account", id, "update_account_associations"),
            PerformableMethod::on_record("Account", id, "clear_downstream_caches")
                .arg(R::Symbol("account_chain".into())),
        ] {
            let job = RubyJob::PerformableMethod(method);
            Call::parse(0, row.shard, &job.tag(), &job.handler())?.perform(env).await?;
        }
    }
    Ok(true)
}
