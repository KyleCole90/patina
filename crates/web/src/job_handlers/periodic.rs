//! Periodic callbacks using course and file services.
use super::{Call, courses};
use canvas_db::courses_rows as db;
use canvas_jobs::worker::{Env, JobError};
use canvas_web_core::routes::{courses::settings::resolve_inherited_bool, files::safe_domain};
use chrono::TimeDelta;

mod alerts;
mod brand;
mod deductions;
mod feeds;
mod garbage;
mod providers;
mod reminders;

pub(super) const TAGS: &[&str] = &[
    "Alerts::DelayedAlertSender.process",
    "Alerts::DelayedAlertSender.evaluate_courses",
    "BrandConfigReconciler.process",
    "BrandConfigReconciler.process_account_async",
    "ExternalFeedAggregator.process",
    "EnrollmentState.recalculate_expired_states",
    "AccessToken.send_expiration_reminders",
    "Attachments::GarbageCollector::ContentExportContextType.delete_content",
    "Attachments::GarbageCollector::ContentExportAndMigrationContextType.delete_content",
    "MissingPolicyApplicator.apply_missing_deductions",
    providers::FEDERATION,
    providers::TICK,
    providers::TAGS[0],
    providers::TAGS[1],
    providers::TAGS[2],
    providers::TAGS[3],
    "Course.sync_with_homeroom",
    "Purgatory.expire_old_purgatories",
];

pub(super) async fn on_permanent_failure(_: &Env<'_>, _: &Call, _: &JobError) -> Result<(), sqlx::Error> {
    Ok(())
}

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    match call.tag.as_str() {
        "Alerts::DelayedAlertSender.process" | "Alerts::DelayedAlertSender.evaluate_courses" => {
            return alerts::run(env, call).await;
        }
        "BrandConfigReconciler.process" | "BrandConfigReconciler.process_account_async" => {
            return brand::run(env, call).await;
        }
        _ => {}
    }
    if !call.args.is_empty() {
        return Err(JobError::new(format!(
            "wrong number of arguments (given {}, expected 0)",
            call.args.len()
        )));
    }
    match call.tag.as_str() {
        "ExternalFeedAggregator.process" => feeds::run(env, call).await,
        "MissingPolicyApplicator.apply_missing_deductions" => deductions::apply(env, call).await,
        "Attachments::GarbageCollector::ContentExportAndMigrationContextType.delete_content" => {
            garbage::collect(env, true).await
        }
        "Attachments::GarbageCollector::ContentExportContextType.delete_content" => garbage::collect(env, false).await,
        providers::FEDERATION | providers::TICK => providers::federation(env, call).await,
        tag if providers::TAGS.contains(&tag) => providers::run(env, call).await,
        "AccessToken.send_expiration_reminders" => reminders::run(env).await,
        "EnrollmentState.recalculate_expired_states" => expired_states(env).await,
        "Course.sync_with_homeroom" => homeroom(env).await,
        "Purgatory.expire_old_purgatories" => purgatories(env).await,
        _ => Err(JobError::new(format!("Unregistered job: {}", call.tag))),
    }
}

async fn expired_states(env: &Env<'_>) -> Result<(), JobError> {
    loop {
        let ids: Vec<i64> = sqlx::query_scalar(
            "SELECT e.id FROM enrollments e JOIN enrollment_states s ON s.enrollment_id=e.id
             WHERE s.state_valid_until<$1 LIMIT 250",
        )
        .bind(env.now())
        .fetch_all(env.pool)
        .await?;
        if ids.is_empty() {
            return Ok(());
        }
        courses::process_states_for_ids(env, &ids).await?;
    }
}

async fn homeroom(env: &Env<'_>) -> Result<(), JobError> {
    let ids: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT c.id,h.id FROM courses c JOIN courses h ON h.id=c.homeroom_course_id
         WHERE h.homeroom_course AND h.workflow_state<>'deleted' AND c.sis_batch_id IS NULL
           AND c.sync_enrollments_from_homeroom AND c.workflow_state<>'deleted' ORDER BY c.id",
    )
    .fetch_all(env.pool)
    .await?;
    for (id, home) in ids {
        let Some(subject) = db::course_by_id(env.pool, id).await? else {
            continue;
        };
        let Some(linked) = db::course_by_id(env.pool, home).await? else {
            continue;
        };
        if subject.homeroom_course
            || !elementary(env, subject.account_id).await?
            || !elementary(env, linked.account_id).await?
        {
            continue;
        }
        let restrict = linked.restrict_enrollments_to_course_dates == Some(true);
        let (start, end, term) = if restrict {
            (linked.start_at, linked.conclude_at, subject.enrollment_term_id)
        } else {
            (subject.start_at, subject.conclude_at, linked.enrollment_term_id)
        };
        if subject.restrict_enrollments_to_course_dates != Some(restrict)
            || (subject.start_at, subject.conclude_at, subject.enrollment_term_id) != (start, end, term)
        {
            let mut stuck: std::collections::BTreeSet<_> = subject
                .stuck_sis_fields
                .as_deref()
                .unwrap_or_default()
                .split(',')
                .filter(|v| !v.is_empty())
                .collect();
            for (field, changed) in [
                ("start_at", subject.start_at != start),
                ("conclude_at", subject.conclude_at != end),
                ("enrollment_term_id", subject.enrollment_term_id != term),
                (
                    "restrict_enrollments_to_course_dates",
                    subject.restrict_enrollments_to_course_dates != Some(restrict),
                ),
            ] {
                if changed {
                    stuck.insert(field);
                }
            }
            let mut conn = env.pool.begin().await?;
            db::update_course_homeroom_sync_dates(&mut conn, id, restrict, start, end, term, env.now()).await?;
            db::set_course_stuck_sis_fields(&mut conn, id, &stuck.into_iter().collect::<Vec<_>>().join(",")).await?;
            sqlx::query(
                "UPDATE courses SET default_view=COALESCE(default_view,'modules'),
                allow_student_wiki_edits=COALESCE('students'=ANY(string_to_array(default_wiki_editing_roles,',')),false)
                WHERE id=$1",
            )
            .bind(id)
            .execute(&mut *conn)
            .await?;
            if subject.uuid.as_deref().unwrap_or_default().is_empty() {
                sqlx::query("UPDATE courses SET uuid=$2 WHERE id=$1 AND coalesce(uuid,'')=''")
                    .bind(id)
                    .bind(canvas_web_core::file_store::generate_uuid())
                    .execute(&mut *conn)
                    .await?;
            }
            conn.commit().await?;
        }
        courses::sync_homeroom_enrollments(env, id, None).await?;
    }
    Ok(())
}

async fn elementary(env: &Env<'_>, account: i64) -> Result<bool, JobError> {
    let chain = db::account_chain(env.pool, account).await?;
    Ok(resolve_inherited_bool(&chain, "enable_as_k5_account", false)
        .map_err(|e| JobError::new(e.0))?
        .0)
}

async fn purgatories(env: &Env<'_>) -> Result<(), JobError> {
    let cutoff = env.now() - TimeDelta::days(180);
    loop {
        let rows:Vec<(i64,Option<String>)>=sqlx::query_as(
            "SELECT id,new_instfs_uuid FROM purgatories WHERE workflow_state='active' AND updated_at<$1 ORDER BY id LIMIT 1000"
        ).bind(cutoff).fetch_all(env.pool).await?;
        if rows.is_empty() {
            return Ok(());
        }
        let mut ids = Vec::with_capacity(rows.len());
        for (id, uuid) in rows {
            if let Some(uuid) = uuid {
                // Purgatory deliberately expires the row even when InstFS fails.
                if !delete_instfs(env, &uuid).await {
                    tracing::warn!(id, "Could not remove expired purgatory file from InstFS");
                }
            }
            ids.push(id);
        }
        sqlx::query("UPDATE purgatories SET workflow_state='expired' WHERE id=ANY($1)")
            .bind(ids)
            .execute(env.pool)
            .await?;
    }
}

async fn delete_instfs(env: &Env<'_>, uuid: &str) -> bool {
    let Ok((host, key)) = safe_domain::instfs_config(env.local) else {
        return false;
    };
    if host.is_empty() || key.is_empty() {
        return false;
    }
    let now = env.now().and_utc().timestamp();
    let resource = format!("/files/{uuid}");
    let token = safe_domain::sign_hs512(&serde_json::json!({"iat":now,"resource":resource,"exp":now+300}), &key);
    let url = format!("{host}{resource}?token={token}");
    matches!(canvas_web_core::canvas_http::request("DELETE",&url,0,env.local).await,Ok(response) if response.status==200)
}

pub(super) async fn site_feature(env: &Env<'_>, name: &str) -> Result<bool, JobError> {
    let admin = canvas_db::accounts::special(env.pool, "site_admin")
        .await?
        .ok_or_else(|| JobError::not_found("Site admin"))?;
    let flags = canvas_flags::Env {
        pool: env.pool,
        registry: env.flags,
        local: env.local,
        site_admin_id: Some(admin.id),
        domain_root_account_id: None,
    };
    let target =
        canvas_flags::Target::existing(&flags, canvas_db::feature_flags::ContextRef::Account(admin.id)).await?;
    Ok(flags.feature_enabled(&target, name).await?)
}
